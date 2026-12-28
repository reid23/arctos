"""Merging one player or team account into another.

A merge moves everything that refers to the source account onto the target
account, then deletes the source and records it as an
:class:`~app.models.user.AccountMerge`, which keeps its id reserved. Both
accounts must be the same kind and real (historical placeholder teams are
merged by claiming instead, see
:mod:`~app.services.historical_claims_service`).

A merge is refused only when the two accounts can't have been one person: they
played against each other, played matches that overlap in time, or both have
results in one side competition (teams also can't have refereed each other).
:meth:`AccountMergeService.preview` lists these conflicts. Anything else both
accounts have, such as registrations for one event or a place on one roster, is
collapsed into one row: see :meth:`AccountMergeService._duplicates`.

Every column that stores a player or team id must be handled here. Foreign keys
are listed in :data:`PLAYER_REFERENCES` / :data:`TEAM_REFERENCES`, and a test
fails when a new foreign key to ``players.id`` or ``teams.id`` is missing.
Columns without a foreign key (``TO.user_id``, ``Match.started_by``, OAuth and
footage owners) and team ids written into schedule text are handled in
:meth:`AccountMergeService._move`.
"""

from __future__ import annotations

import re
from dataclasses import dataclass, field
from datetime import datetime

from app.domain.enums import RegistrationStatus, TeamRegistrationStatus
from app.error_values import Err, Ok, Result
from app.exceptions import ArctosError, NotFoundError, ValidationError
from models import (
    TO,
    AccountMerge,
    BracketLabeledTeam,
    Camera,
    HeadRef,
    HeadRefAllowList,
    Injury,
    Match,
    MatchNote,
    MatchPlayer,
    MatchReferee,
    OAuthAuthorizationCode,
    OAuthClient,
    OAuthToken,
    Player,
    PlayerRegistration,
    ScriptVariable,
    SideComp,
    SideCompEntryNumber,
    SideCompRegistration,
    SideCompResult,
    Tag,
    Team,
    TeamClaimInvitation,
    TeamClaimRequest,
    TeamManager,
    TeamRegistration,
    Tournament,
    db,
)

#: Foreign keys to ``players.id``, with how the preview describes them.
PLAYER_REFERENCES = (
    (PlayerRegistration.player, "event and league registrations"),
    (SideCompRegistration.player, "side competition entries"),
    (SideCompEntryNumber.player, "side competition entry numbers"),
    (MatchPlayer.player_id, "match rosters"),
    (MatchNote.created_by, "match notes written"),
    (MatchNote.player_id, "match notes and penalties about this account"),
    (Injury.player, "injury records"),
    (HeadRef.player, "head referee assignments"),
    (HeadRefAllowList.player_id, "head referee permissions"),
    (TeamManager.player_id, "teams managed"),
)

#: Foreign keys to ``teams.id``, with how the preview describes them.
TEAM_REFERENCES = (
    (TeamRegistration.team, "event and league registrations"),
    (PlayerRegistration.team, "player registrations on the roster"),
    (Match.team1, "matches"),
    (Match.team2, "matches"),
    (MatchReferee.team_id, "refereeing assignments"),
    (Tag.team, "schedule tags"),
    (TeamManager.team_id, "managers"),
    (TeamClaimInvitation.placeholder_team, "historical team claims"),
    (TeamClaimInvitation.invited_team, "historical team claims"),
    (TeamClaimRequest.placeholder_team, "historical team claims"),
    (TeamClaimRequest.requesting_team, "historical team claims"),
)

_INACTIVE_PLAYER_REGISTRATION = (RegistrationStatus.CANCELLED, RegistrationStatus.REJECTED)


@dataclass
class MergePreview:
    """What merging *source* into *target* would do.

    Attributes:
        source: The account that would be deleted.
        target: The account that would receive everything.
        moves: ``(description, count)`` for each kind of record that moves.
        conflicts: Human-readable problems that block the merge.
    """

    source: Player | Team
    target: Player | Team
    moves: list[tuple[str, int]] = field(default_factory=list)
    conflicts: list[str] = field(default_factory=list)


def _user_type(account: Player | Team) -> str:
    return "team" if isinstance(account, Team) else "player"


def _event_name(event: str) -> str:
    tournament = db.session.get(Tournament, event)
    return tournament.name if tournament else event


def _match_label(match: Match) -> str:
    return f"{match.name} ({_event_name(match.event)})"


def _played_span(match: Match) -> tuple[datetime, datetime] | None:
    """When *match* was played, or ``None`` unless it has both a start and an end time."""
    start = match.confirmed_start_time or match.started_at
    if start is None or match.completed_time is None:
        return None
    return start, match.completed_time


def _overlap_conflicts(source_id: str, source_matches: set[str], target_id: str, target_matches: set[str]) -> list[str]:
    """Two different matches, one per account, played at the same time."""

    def played(uuids: set[str]) -> list[tuple[Match, tuple[datetime, datetime]]]:
        matches = Match.query.filter(Match.uuid.in_(uuids)).order_by(Match.event, Match.name).all()
        return [(match, span) for match in matches if (span := _played_span(match)) is not None]

    target_played = played(target_matches - source_matches)
    conflicts = []
    for source_match, (source_start, source_end) in played(source_matches - target_matches):
        for target_match, (target_start, target_end) in target_played:
            if source_start < target_end and target_start < source_end:
                conflicts.append(
                    f"{source_id} was in {_match_label(source_match)} while {target_id} was in "
                    f"{_match_label(target_match)} at the same time."
                )
    return conflicts


def _entry_number_scope(comp_id: int) -> str:
    comp = db.session.get(SideComp, comp_id)
    tournament = db.session.get(Tournament, comp.event)
    return SideCompEntryNumber.scope_for_tournament(comp.event, tournament.league_id if tournament else None)


def _has_side_comp_results(registration: SideCompRegistration) -> bool:
    return (
        SideCompResult.query.filter(
            (SideCompResult.player == registration.id) | (SideCompResult.opponent == registration.id)
        ).first()
        is not None
    )


def _shared_side_comp_registrations(
    source_id: str, target_id: str
) -> list[tuple[SideCompRegistration, SideCompRegistration]]:
    """``(source registration, target registration)`` for each side competition both entered."""
    target_by_comp = {row.comp: row for row in SideCompRegistration.query.filter_by(player=target_id)}
    return [
        (row, target_by_comp[row.comp])
        for row in SideCompRegistration.query.filter_by(player=source_id).order_by(SideCompRegistration.comp)
        if row.comp in target_by_comp
    ]


def _registration_duplicates(model, column, source_id: str, target_id: str, inactive_statuses) -> list:
    """Rows to delete where both accounts have registrations for one event or league.

    The target's rows stay, unless only the source has an active one: then the
    source's rows stay and the target's inactive ones go.
    """
    source_rows = model.query.filter(column == source_id).all()
    target_rows = model.query.filter(column == target_id).all()
    drops = []
    for scope in {(row.event, row.league_id) for row in source_rows} & {
        (row.event, row.league_id) for row in target_rows
    }:
        source_in_scope = [row for row in source_rows if (row.event, row.league_id) == scope]
        target_in_scope = [row for row in target_rows if (row.event, row.league_id) == scope]

        def active(rows) -> bool:
            return any(row.status not in inactive_statuses for row in rows)

        if active(source_in_scope) and not active(target_in_scope):
            drops += target_in_scope
        else:
            drops += source_in_scope
    return drops


class AccountMergeService:
    @staticmethod
    def load_account(account_id: str, user_type: str) -> Result[Player | Team, ArctosError]:
        """The real (non-placeholder) player or team with *account_id*."""
        model = Team if user_type == "team" else Player
        account = db.session.get(model, account_id)
        if account is None or getattr(account, "placeholder_event", None):
            return Err(NotFoundError("Account not found"))
        return Ok(account)

    @staticmethod
    def preview(source: Player | Team, target: Player | Team) -> Result[MergePreview, ArctosError]:
        """Describe merging *source* into *target*, including any conflicts."""
        if type(source) is not type(target):
            return Err(
                ValidationError("You can only merge a player account with a player account, or a team with a team.")
            )
        if source.id == target.id:
            return Err(ValidationError("That's the account you're signed in to."))
        result = MergePreview(source=source, target=target)
        user_type = _user_type(source)
        dropped = AccountMergeService._duplicates(source.id, target.id, user_type)

        def moving(column, rows) -> int:
            return len(rows) - sum(1 for row in dropped if type(row) is column.class_ and row in rows)

        references = TEAM_REFERENCES if user_type == "team" else PLAYER_REFERENCES
        counts: dict[str, int] = {}
        for column, description in references:
            count = moving(column, column.class_.query.filter(column == source.id).all())
            if count:
                counts[description] = counts.get(description, 0) + count
        organizer_roles = moving(TO.user_id, TO.query.filter_by(user_id=source.id, user_type=user_type).all())
        if organizer_roles:
            counts["organizer roles"] = organizer_roles
        apps = OAuthClient.query.filter_by(owner_id=source.id, owner_type=user_type).count()
        if apps:
            counts["registered developer apps"] = apps
        result.moves = list(counts.items())

        if user_type == "team":
            result.conflicts = AccountMergeService._team_conflicts(source.id, target.id)
        else:
            result.conflicts = AccountMergeService._player_conflicts(source.id, target.id)
        return Ok(result)

    @staticmethod
    def _player_conflicts(source_id: str, target_id: str) -> list[str]:
        conflicts = []
        source_sides = {row.match_uuid: row.side for row in MatchPlayer.query.filter_by(player_id=source_id)}
        target_sides = {row.match_uuid: row.side for row in MatchPlayer.query.filter_by(player_id=target_id)}
        opposed = [
            uuid for uuid in source_sides.keys() & target_sides.keys() if source_sides[uuid] != target_sides[uuid]
        ]
        for match in Match.query.filter(Match.uuid.in_(opposed)).order_by(Match.event, Match.name):
            conflicts.append(f"{source_id} and {target_id} played against each other in {_match_label(match)}.")
        conflicts += _overlap_conflicts(source_id, set(source_sides), target_id, set(target_sides))
        for source_registration, target_registration in _shared_side_comp_registrations(source_id, target_id):
            if _has_side_comp_results(source_registration) and _has_side_comp_results(target_registration):
                comp = db.session.get(SideComp, source_registration.comp)
                conflicts.append(f"Both accounts have results in the side competition {comp.name}.")
        return conflicts

    @staticmethod
    def _team_conflicts(source_id: str, target_id: str) -> list[str]:
        """Matches where the merged team would fill two slots, or that it would play at the same time."""
        ids = (source_id, target_id)
        slots_by_match: dict[str, list[str]] = {}
        for match in Match.query.filter(Match.team1.in_(ids) | Match.team2.in_(ids)):
            slots_by_match.setdefault(match.uuid, []).extend([match.team1, match.team2])
        for row in MatchReferee.query.filter(MatchReferee.team_id.in_(ids)):
            slots_by_match.setdefault(row.match_uuid, []).append(row.team_id)
        shared = [uuid for uuid, slots in slots_by_match.items() if source_id in slots and target_id in slots]
        conflicts = [
            f"{source_id} and {target_id} were both in {_match_label(match)}, as opponents or referees."
            for match in Match.query.filter(Match.uuid.in_(shared)).order_by(Match.event, Match.name)
        ]
        source_matches = {uuid for uuid, slots in slots_by_match.items() if source_id in slots}
        target_matches = {uuid for uuid, slots in slots_by_match.items() if target_id in slots}
        conflicts += _overlap_conflicts(source_id, source_matches, target_id, target_matches)
        return conflicts

    @staticmethod
    def _duplicates(source_id: str, target_id: str, user_type: str) -> list:
        """Rows that merging would delete because the other account already has the same thing.

        Reads only; :meth:`_move` deletes them and :meth:`preview` leaves them out of its counts.
        """

        def source_rows_also_on_target(model, owner_column, *scope_columns) -> list:
            return [
                row
                for row in model.query.filter(owner_column == source_id).all()
                if model.query.filter(
                    owner_column == target_id, *(column == getattr(row, column.key) for column in scope_columns)
                ).first()
                is not None
            ]

        if user_type == "player":
            drops = _registration_duplicates(
                PlayerRegistration, PlayerRegistration.player, source_id, target_id, _INACTIVE_PLAYER_REGISTRATION
            )
            drops += source_rows_also_on_target(HeadRefAllowList, HeadRefAllowList.player_id, HeadRefAllowList.event)
            drops += source_rows_also_on_target(HeadRef, HeadRef.player, HeadRef.event)
            drops += source_rows_also_on_target(TeamManager, TeamManager.player_id, TeamManager.team_id)
            drops += source_rows_also_on_target(MatchPlayer, MatchPlayer.player_id, MatchPlayer.match_uuid)
            drops += source_rows_also_on_target(
                SideCompEntryNumber, SideCompEntryNumber.player, SideCompEntryNumber.scope
            )
            for source_registration, target_registration in _shared_side_comp_registrations(source_id, target_id):
                keep_source = _has_side_comp_results(source_registration) and not _has_side_comp_results(
                    target_registration
                )
                drops.append(target_registration if keep_source else source_registration)
        else:
            drops = _registration_duplicates(
                TeamRegistration, TeamRegistration.team, source_id, target_id, (TeamRegistrationStatus.CANCELLED,)
            )
            drops += source_rows_also_on_target(TeamManager, TeamManager.team_id, TeamManager.player_id)
            drops += source_rows_also_on_target(
                TeamClaimRequest, TeamClaimRequest.requesting_team, TeamClaimRequest.placeholder_team
            )
        drops += [
            role
            for role in TO.query.filter_by(user_id=source_id, user_type=user_type).all()
            if TO.query.filter_by(
                user_id=target_id, user_type=user_type, event=role.event, league_id=role.league_id
            ).first()
            is not None
        ]
        return drops

    @staticmethod
    def merge(source: Player | Team, target: Player | Team) -> Result[None, ArctosError]:
        """Move everything from *source* to *target*, then delete *source*.

        Refused (nothing changes) when :meth:`preview` reports conflicts.
        """
        preview = AccountMergeService.preview(source, target).Q()
        if preview.conflicts:
            return Err(ValidationError("These accounts can't be merged yet: " + " ".join(preview.conflicts)))
        source_id, target_id, user_type = source.id, target.id, _user_type(source)
        AccountMergeService._fill_blank_profile_fields(source, target)
        db.session.flush()
        db.session.expire_all()
        AccountMergeService._move(source_id, target_id, user_type)
        db.session.add(AccountMerge(source_id=source_id, source_type=user_type, target_id=target_id))
        model = Team if user_type == "team" else Player
        model.query.filter_by(id=source_id).delete(synchronize_session=False)
        db.session.commit()
        return Ok(None)

    @staticmethod
    def _fill_blank_profile_fields(source: Player | Team, target: Player | Team) -> None:
        """Copy profile fields the target leaves empty; move Google sign-in if the target has none."""
        for column in type(target).__table__.columns:
            if column.name in ("id", "google_id", "placeholder_event"):
                continue
            if getattr(target, column.name) in (None, "", []) and getattr(source, column.name) not in (None, "", []):
                setattr(target, column.name, getattr(source, column.name))
        if target.google_id is None and source.google_id is not None:
            google_id = source.google_id
            source.google_id = None
            db.session.flush()
            target.google_id = google_id

    @staticmethod
    def _move(source_id: str, target_id: str, user_type: str) -> None:
        def repoint(column) -> None:
            column.class_.query.filter(column == source_id).update({column.key: target_id}, synchronize_session=False)

        target_entry_numbers = {row.scope: row.number for row in SideCompEntryNumber.query.filter_by(player=target_id)}
        for row in AccountMergeService._duplicates(source_id, target_id, user_type):
            db.session.delete(row)
        db.session.flush()

        if user_type == "player":
            for registration in SideCompRegistration.query.filter_by(player=source_id).all():
                number = target_entry_numbers.get(_entry_number_scope(registration.comp))
                if number is not None:
                    registration.entry_number = number
            db.session.flush()
            for column, _description in PLAYER_REFERENCES:
                repoint(column)
        else:
            for column, _description in TEAM_REFERENCES:
                repoint(column)
            AccountMergeService._rewrite_team_id_in_schedule_text(source_id, target_id)

        TO.query.filter_by(user_id=source_id, user_type=user_type).update(
            {"user_id": target_id}, synchronize_session=False
        )
        for column in (Match.started_by, Match.finalized_by, SideCompResult.ref):
            repoint(column)
        Camera.query.filter_by(uploaded_by_user_id=source_id, uploaded_by_user_type=user_type).update(
            {"uploaded_by_user_id": target_id}, synchronize_session=False
        )
        OAuthClient.query.filter_by(owner_id=source_id, owner_type=user_type).update(
            {"owner_id": target_id}, synchronize_session=False
        )
        OAuthToken.query.filter_by(user_id=source_id, user_type=user_type).update(
            {"access_token_revoked": True, "refresh_token_revoked": True}, synchronize_session=False
        )
        OAuthAuthorizationCode.query.filter_by(user_id=source_id, user_type=user_type).delete(synchronize_session=False)

    @staticmethod
    def _rewrite_team_id_in_schedule_text(source_id: str, target_id: str) -> None:
        """Team ids are also typed into match slots, bracket labels, and script expressions."""
        for column in (Match.team1_initial, Match.team2_initial):
            Match.query.filter(column == source_id).update({column.key: target_id}, synchronize_session=False)
        MatchReferee.query.filter_by(initial=source_id).update({"initial": target_id}, synchronize_session=False)
        BracketLabeledTeam.query.filter_by(team=source_id).update({"team": target_id}, synchronize_session=False)
        literal = re.compile(r"\[" + re.escape(source_id) + r"\]")
        for model, attribute in ((Tag, "expression"), (ScriptVariable, "expression"), (Match, "skip_condition")):
            column = getattr(model, attribute)
            for row in model.query.filter(column.contains(f"[{source_id}]")).all():
                setattr(row, attribute, literal.sub(f"[{target_id}]", getattr(row, attribute)))
        db.session.flush()
