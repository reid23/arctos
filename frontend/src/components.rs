//! Reusable UI components.

mod action_recovery;
pub use action_recovery::{ActionRecovery, RegistrationIntent, RequestEpoch};

mod appearance_menu;
mod ass_entry;
mod banner_upload;
mod change_password_card;
mod checkout;
mod confirm_dialog;
mod connected_apps_card;
mod edit_registration_modal;
mod event_about;
mod event_header;
mod event_teams_list;
mod image_crop;
mod league_penalty_types_table;
mod league_registration_buttons;
mod license_key;
mod markdown;
mod modal;
mod organize_menu;
mod organizer_tools;
mod paid_entries;
mod page_intro;
mod payout_account;
mod penalty_display;
mod pending_invitations;
mod player_pompfen;
mod profile_bio;
mod profile_header;
mod profile_image_editor;
mod registration_entry;
mod results_games_table;
mod results_sort_header;
mod schedule_item;
mod sidecomp_weapon_modal;
mod team_registration_help_modal;
pub use schedule_item::{
    activity_time_label, activity_time_range, ScheduleItemDetails, ScheduleItemDialog,
};
mod team_label;
mod team_token_input;

pub use appearance_menu::AppearanceMenu;
pub use ass_entry::AssEntry;
pub use banner_upload::{BannerAccountKind, BannerUpload};
pub use change_password_card::ChangePasswordCard;
pub use checkout::{
    continue_to_checkout, registrant_kind, use_checkout_options, CheckoutFeeNotice, PayNowNotice,
};
pub use confirm_dialog::ConfirmDialog;
pub use connected_apps_card::ConnectedAppsCard;
pub use edit_registration_modal::{EditRegistrationContext, EditRegistrationModal};
pub use event_about::EventAbout;
pub use event_header::{EventBannerPhoto, EventHeader, EventLicenseStatus, EventTab, EventTabs};
pub use event_teams_list::EventTeamsList;
pub use league_penalty_types_table::LeaguePenaltyTypesTable;
pub use league_registration_buttons::LeagueRegistrationButtons;
pub use license_key::LicenseKeySection;
pub use markdown::Markdown;
pub use modal::{Modal, ModalKind, ModalSize};
pub use organize_menu::{OrganizeContext, OrganizeMenu};
pub use organizer_tools::OrganizerTools;
pub use paid_entries::{
    use_scope_paid_entries, OrganizerWithdrawDialog, OrganizerWithdrawal, PaidEntryScope,
    PrepaidEntryNotice, ScopePaidEntries, WithdrawEntryChoice,
};
pub use page_intro::PageIntro;
pub use payout_account::{OnlinePaymentsCard, PayoutAccountCard};
pub use penalty_display::PenaltyDisplay;
pub use pending_invitations::PendingInvitations;
pub use player_pompfen::PlayerPompfen;
pub use profile_bio::ProfileBio;
pub use profile_header::ProfileHeader;
pub use profile_image_editor::{ImageDraft, ProfileImageControls, ProfileImageEditor};
pub use registration_entry::{has_existing_registration, ExistingRegistration};
pub use results_games_table::{rows_for_team, ResultsGamesTable};
pub use results_sort_header::ResultsSortHeader;
pub use sidecomp_weapon_modal::{
    default_allowed_weapons, pompfen_by_id, AllowedWeaponsCheckboxes, PompfenIcon,
    SideCompRegistrationMode, SideCompWeaponModal, PROFILE_POMPFEN,
};
pub use team_label::{TeamLabel, TeamLabelStyle, TeamSlot};
pub use team_registration_help_modal::TeamRegistrationHelpModal;
pub use team_token_input::{all_tokens_known, resolve_value_to_team_ids, TeamSelectionField};

mod record_timestamp;
mod registration_badges;
mod registration_status;
pub use record_timestamp::RecordTimestamp;
pub use registration_badges::{PaymentStatusBadge, RegistrationStatusBadge, WaiverStatusBadge};

mod tool_page_header;
pub use tool_page_header::ToolPageHeader;

mod settings_save_actions;
pub use settings_save_actions::{SettingsSaveActions, SettingsSaveJump};
