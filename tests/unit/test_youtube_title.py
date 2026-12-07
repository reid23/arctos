"""Tests for fitting match footage titles into YouTube's title length limit."""

from __future__ import annotations

import pytest

from app.utils.youtube_upload import (
    YOUTUBE_TITLE_MAX_LENGTH,
    _fit_youtube_title,
    _team_labels_for_youtube_title,
    _TeamTitleLabels,
)


def _title(team1: _TeamTitleLabels, team2: _TeamTitleLabels, event_name: str = "Cup") -> str:
    return _fit_youtube_title(
        event_name=event_name,
        match_name="Final",
        team1=team1,
        team2=team2,
        camera_name="Camera",
        field_name="Field 1",
    )


@pytest.mark.unit
@pytest.mark.parametrize(
    ("team1", "team2", "expected"),
    [
        (
            _TeamTitleLabels(name="Alpha", shortname="A"),
            _TeamTitleLabels(name="Beta", shortname="B"),
            "[Cup] Final: Alpha vs Beta (Camera on Field 1)",
        ),
        (
            _TeamTitleLabels(name="A" * 40, shortname="ALP"),
            _TeamTitleLabels(name="B" * 40, shortname="BET"),
            "[Cup] Final: ALP vs BET (Camera on Field 1)",
        ),
        (
            _TeamTitleLabels(name="A" * 70, shortname="A" * 70),
            _TeamTitleLabels(name="B" * 20, shortname="BET"),
            f"[Cup] Final: {'A' * 70} vs BET (Field 1)",
        ),
    ],
    ids=["fits-as-is", "fits-with-shortnames", "fits-without-camera"],
)
def test_fit_youtube_title_uses_first_stage_that_fits(team1, team2, expected):
    assert _title(team1, team2) == expected


@pytest.mark.unit
def test_fit_youtube_title_truncates_last_stage_with_ellipsis():
    team1 = _TeamTitleLabels(name="A" * 80, shortname="A" * 80)
    team2 = _TeamTitleLabels(name="B" * 60, shortname="BET")
    title = _title(team1, team2)
    assert len(title) == YOUTUBE_TITLE_MAX_LENGTH
    assert title == f"[Cup] Final: {'A' * 80} vs BET (Field 1)"[: YOUTUBE_TITLE_MAX_LENGTH - 1] + "…"


@pytest.mark.unit
def test_fit_youtube_title_replaces_angle_brackets():
    team1 = _TeamTitleLabels(name="<3 Club", shortname="<3")
    team2 = _TeamTitleLabels(name="Arrows >>", shortname="ARR")
    assert _title(team1, team2) == "[Cup] Final: ‹3 Club vs Arrows ›› (Camera on Field 1)"


@pytest.mark.unit
@pytest.mark.parametrize(("shortname", "expected_shortname"), [("PSD", "PSD"), (None, "Pseudo")])
def test_team_labels_fall_back_to_name_without_shortname(test_db, tournament, team, shortname, expected_shortname):
    from app.domain.enums import TeamRegistrationStatus
    from models import TeamRegistration, db

    db.session.add(
        TeamRegistration(
            event=tournament.url,
            team=team.id,
            pseudonym="Pseudo",
            shortname=shortname,
            status=TeamRegistrationStatus.CONFIRMED,
        )
    )
    db.session.commit()
    assert _team_labels_for_youtube_title(tournament, team.id, "T1") == _TeamTitleLabels(
        name="Pseudo", shortname=expected_shortname
    )
