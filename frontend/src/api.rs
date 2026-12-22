use crate::types::*;
use dioxus::prelude::*;
use reqwest::Client;
use serde_json::Value;

pub mod public_events;

/// Same-origin requests work behind nginx and the Dioxus development proxy,
/// including when a phone opens the dev server over the local network.
/// An explicit build-time override remains available for separate API hosts.
pub fn base_url() -> String {
    if let Some(base) = option_env!("ARCTOS_API_BASE").filter(|base| !base.is_empty()) {
        return base.trim_end_matches('/').to_string();
    }
    #[cfg(target_arch = "wasm32")]
    {
        let origin = web_sys::window()
            .and_then(|window| window.location().origin().ok())
            .unwrap_or_default();
        format!("{origin}{}", crate::public_navigation::document_prefix())
    }
    #[cfg(not(target_arch = "wasm32"))]
    {
        "http://127.0.0.1:5006".to_string()
    }
}

/// Resolve stored upload paths and existing public file URLs against the API.
pub fn static_file_url(path: &str) -> String {
    static_file_url_for_base(&base_url(), path)
}

fn static_file_url_for_base(base: &str, path: &str) -> String {
    let path = path.trim();
    if path.starts_with("https://") || path.starts_with("http://") {
        return path.to_string();
    }
    let relative = path.trim_start_matches('/');
    let base = base.trim_end_matches('/');
    if relative.starts_with("static/") {
        format!("{base}/{relative}")
    } else if relative.starts_with("uploads/") || !path.starts_with('/') {
        format!("{base}/static/{relative}")
    } else {
        // Older records can point at a public route such as /event/waiver.
        format!("{base}/{relative}")
    }
}

#[cfg(test)]
mod static_file_url_tests {
    use super::static_file_url_for_base;

    #[test]
    fn uploaded_waivers_resolve_under_static_without_duplicate_prefixes() {
        let expected = "http://localhost:8080/static/uploads/waivers/cup/waiver.pdf";
        for path in [
            "uploads/waivers/cup/waiver.pdf",
            "/uploads/waivers/cup/waiver.pdf",
            "static/uploads/waivers/cup/waiver.pdf",
            "/static/uploads/waivers/cup/waiver.pdf",
        ] {
            assert_eq!(
                static_file_url_for_base("http://localhost:8080/", path),
                expected
            );
        }
    }

    #[test]
    fn existing_public_urls_and_backend_subpaths_are_preserved() {
        assert_eq!(
            static_file_url_for_base("https://events.example/arctos/", "/cup/waiver"),
            "https://events.example/arctos/cup/waiver"
        );
        assert_eq!(
            static_file_url_for_base("https://events.example", "https://files.example/waiver.pdf"),
            "https://files.example/waiver.pdf"
        );
        assert_eq!(
            static_file_url_for_base("https://events.example", "//other.example/waiver.pdf"),
            "https://events.example/other.example/waiver.pdf"
        );
    }
}

fn base() -> String {
    base_url()
}

fn client() -> Client {
    Client::new()
}

fn with_credentials(req: reqwest::RequestBuilder) -> reqwest::RequestBuilder {
    // The directory cache is intentionally conservative: any state-changing
    // request (including login/logout) invalidates it before the next visit.
    // Non-cloneable request bodies are writes in this client and invalidate too.
    let read_only = req.try_clone().and_then(|copy| copy.build().ok())
        .is_some_and(|request| matches!(request.method().as_str(), "GET" | "HEAD" | "OPTIONS")
            // This POST is a pure rendering transformation used while reading.
            || (request.method().as_str() == "POST" && request.url().path().ends_with("/_api/render-markdown")));
    if !read_only {
        crate::league_cache::invalidate();
    }
    #[cfg(target_arch = "wasm32")]
    {
        req.fetch_credentials_include()
    }
    #[cfg(not(target_arch = "wasm32"))]
    {
        req
    }
}

fn truncate_error_body(text: &str, max_len: usize) -> String {
    let t = text.trim();
    if t.len() <= max_len {
        t.to_string()
    } else {
        format!(
            "{}... ({} bytes total). Check server logs for full error.",
            &t[..t.floor_char_boundary(max_len)],
            t.len()
        )
    }
}

#[derive(serde::Deserialize)]
pub struct StatusResponse {
    pub success: bool,
    #[allow(dead_code)]
    pub message: Option<String>,
    pub error: Option<String>,
}

#[derive(serde::Deserialize)]
struct LicenseRedeemResponse {
    team_allowance: u32,
}

fn license_url(kind: &str, target_url: &str) -> String {
    if kind == "league" {
        format!("{}/_api/leagues/{}/license", base(), target_url)
    } else {
        format!("{}/_api/{}/license", base(), target_url)
    }
}

pub async fn redeem_license(kind: &str, target_url: &str, key: &str) -> Result<u32, String> {
    let response = with_credentials(
        client()
            .post(license_url(kind, target_url))
            .json(&serde_json::json!({ "key": key })),
    )
    .send()
    .await
    .map_err(|error| error.to_string())?;
    let body: LicenseRedeemResponse = response_json(response).await?;
    Ok(body.team_allowance)
}

pub async fn clear_license(kind: &str, target_url: &str) -> Result<(), String> {
    let response = with_credentials(client().delete(license_url(kind, target_url)))
        .send()
        .await
        .map_err(|error| error.to_string())?;
    let body: StatusResponse = response_json(response).await?;
    if body.success {
        Ok(())
    } else {
        Err(body
            .error
            .unwrap_or_else(|| "Could not remove the license.".into()))
    }
}

#[derive(serde::Deserialize)]
pub struct CreateTournamentResponse {
    pub success: bool,
    #[allow(dead_code)]
    pub message: Option<String>,
    pub error: Option<String>,
    pub url: Option<String>,
}

async fn response_json<T: serde::de::DeserializeOwned>(
    resp: reqwest::Response,
) -> Result<T, String> {
    if !resp.status().is_success() {
        let status = resp.status();
        let text = resp.text().await.unwrap_or_default();
        // If the body is JSON with an "error" field, use that for a friendlier message
        if let Ok(v) = serde_json::from_str::<Value>(&text) {
            if let Some(msg) = v.get("error").and_then(|e| e.as_str()) {
                return Err(msg.to_string());
            }
        }
        let truncated = truncate_error_body(&text, 200);
        return Err(format!("Server returned error {}: {}", status, truncated));
    }

    // Check content type
    let ct_str = resp
        .headers()
        .get("content-type")
        .and_then(|ct| ct.to_str().ok())
        .map(|s| s.to_string());
    if let Some(ct) = ct_str.as_deref() {
        if !ct.contains("application/json") {
            let text = resp.text().await.unwrap_or_default();
            let truncated = truncate_error_body(&text, 200);
            return Err(format!(
                "Server returned non-JSON (content-type: {}). Maybe the backend is not running or /_api/ routes are missing. Body: {}",
                ct,
                truncated
            ));
        }
    }

    resp.json::<T>().await.map_err(|e| e.to_string())
}

/// Only an explicit 401 proves that there is no signed-in session. A failed
/// connection or an unexpected response must not be presented as a logout.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AccountError {
    Unauthenticated,
    Unavailable,
}

impl std::fmt::Display for AccountError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::Unauthenticated => "Log in to continue.",
            Self::Unavailable => "Your account could not be checked. Try again.",
        })
    }
}

impl std::error::Error for AccountError {}

fn account_status_error(status: u16) -> Option<AccountError> {
    match status {
        200..=299 => None,
        401 => Some(AccountError::Unauthenticated),
        _ => Some(AccountError::Unavailable),
    }
}

pub async fn me() -> Result<User, AccountError> {
    let c = client();
    let r = with_credentials(c.get(format!("{}/_api/me", base())))
        .send()
        .await
        .map_err(|_| AccountError::Unavailable)?;
    if let Some(error) = account_status_error(r.status().as_u16()) {
        return Err(error);
    }
    response_json(r)
        .await
        .map_err(|_| AccountError::Unavailable)
}

#[cfg(test)]
mod account_error_tests {
    use super::{account_status_error, AccountError};

    #[test]
    fn only_unauthorized_me_response_means_signed_out() {
        assert_eq!(
            account_status_error(401),
            Some(AccountError::Unauthenticated)
        );
        for status in [302, 400, 403, 404, 408, 409, 429, 500, 502, 503, 504] {
            assert_eq!(
                account_status_error(status),
                Some(AccountError::Unavailable)
            );
        }
    }

    #[test]
    fn success_still_requires_a_valid_user_body() {
        assert_eq!(account_status_error(200), None);
        assert!(serde_json::from_str::<crate::types::User>("{}").is_err());
    }
}

pub async fn login(username: &str, password: &str) -> Result<User, String> {
    let c = client();
    let body = serde_json::json!({ "username": username, "password": password });
    let r = with_credentials(c.post(format!("{}/_api/login", base())).json(&body))
        .send()
        .await
        .map_err(|e| e.to_string())?;
    response_json(r).await
}

pub async fn logout() -> Result<(), String> {
    let c = client();
    let r = with_credentials(c.post(format!("{}/_api/logout", base())))
        .send()
        .await
        .map_err(|e| e.to_string())?;
    if !r.status().is_success() {
        return Err("Logout failed".to_string());
    }
    Ok(())
}

pub async fn change_password(current_password: &str, new_password: &str) -> Result<(), String> {
    let c = client();
    let body = serde_json::json!({
        "current_password": current_password,
        "new_password": new_password
    });
    let r = with_credentials(
        c.post(format!("{}/_api/change-password", base()))
            .json(&body),
    )
    .send()
    .await
    .map_err(|e| e.to_string())?;
    if !r.status().is_success() {
        let status = r.status();
        let text = r.text().await.unwrap_or_default();
        if let Ok(v) = serde_json::from_str::<Value>(&text) {
            if let Some(msg) = v.get("error").and_then(|e| e.as_str()) {
                return Err(msg.to_string());
            }
        }
        return Err(format!("Server returned error {}: {}", status, text));
    }
    Ok(())
}

pub async fn register(
    username: &str,
    password: &str,
    name: &str,
    user_type: &str,
) -> Result<User, String> {
    let c = client();
    let body = serde_json::json!({
        "username": username,
        "password": password,
        "name": name,
        "user_type": user_type
    });
    let r = with_credentials(c.post(format!("{}/_api/register", base())).json(&body))
        .send()
        .await
        .map_err(|e| e.to_string())?;
    response_json(r).await
}

pub async fn check_username(username: &str) -> Result<CheckUsernameResponse, String> {
    let c = client();
    let r = c
        .get(format!("{}/_api/check-username", base()))
        .query(&[("username", username)])
        .send()
        .await
        .map_err(|e| e.to_string())?;
    response_json(r).await
}

pub async fn tournament_detail(tournament_url: &str) -> Result<TournamentDetailResponse, String> {
    let c = client();
    let r = with_credentials(c.get(format!("{}/_api/tournaments/{}", base(), tournament_url)))
        .send()
        .await
        .map_err(|e| e.to_string())?;
    if r.status().as_u16() == 404 {
        return Err("Not found".to_string());
    }
    response_json(r).await
}

pub async fn start_match_data(
    tournament_url: &str,
    match_id: &str,
) -> Result<StartMatchResponse, String> {
    let c = client();
    let r = with_credentials(c.get(format!(
        "{}/_api/tournaments/{}/start-match?match_id={}",
        base(),
        tournament_url,
        match_id
    )))
    .send()
    .await
    .map_err(|e| e.to_string())?;
    response_json(r).await
}

pub async fn start_match(
    tournament_url: &str,
    req: &StartMatchRequest,
) -> Result<StartMatchPostResponse, String> {
    let c = client();
    let r = with_credentials(
        c.post(format!(
            "{}/_api/tournaments/{}/start-match",
            base(),
            tournament_url
        ))
        .json(req),
    )
    .send()
    .await
    .map_err(|e| e.to_string())?;
    response_json(r).await
}

pub async fn finalize_match_data(
    tournament_url: &str,
    match_id: &str,
) -> Result<FinalizeMatchResponse, String> {
    let c = client();
    let r = with_credentials(c.get(format!(
        "{}/_api/tournaments/{}/finalize-match?match_id={}",
        base(),
        tournament_url,
        match_id
    )))
    .send()
    .await
    .map_err(|e| e.to_string())?;
    response_json(r).await
}

pub async fn finalize_match(
    tournament_url: &str,
    req: &FinalizeMatchRequest,
) -> Result<FinalizeMatchPostResponse, String> {
    let c = client();
    let r = with_credentials(
        c.post(format!(
            "{}/_api/tournaments/{}/finalize-match",
            base(),
            tournament_url
        ))
        .json(req),
    )
    .send()
    .await
    .map_err(|e| e.to_string())?;
    response_json(r).await
}

async fn post_form_status(
    url: &str,
    params: &[(String, String)],
) -> Result<StatusResponse, String> {
    let c = client();
    let r = with_credentials(c.post(url).form(params))
        .send()
        .await
        .map_err(|e| e.to_string())?;
    response_json(r).await
}

pub async fn update_tournament_settings(
    tournament_url: &str,
    params: &[(String, String)],
) -> Result<StatusResponse, String> {
    let url = format!("{}/_api/{}/update-settings", base(), tournament_url);
    post_form_status(&url, params).await
}

/// Save settings and the selected waiver together. Multipart also identifies
/// the complete-save validation contract when no new file is selected.
pub async fn save_tournament_settings(
    tournament_url: &str,
    params: &[(String, String)],
    waiver: Option<bytes::Bytes>,
    filename: Option<String>,
) -> Result<StatusResponse, String> {
    let mut form = reqwest::multipart::Form::new();
    for (key, value) in params {
        form = form.text(key.clone(), value.clone());
    }
    save_settings_multipart(
        format!("{}/_api/{}/update-settings", base(), tournament_url),
        form,
        waiver,
        filename,
    )
    .await
}

pub async fn save_league_settings(
    league_url: &str,
    params: &std::collections::HashMap<String, serde_json::Value>,
    waiver: Option<bytes::Bytes>,
    filename: Option<String>,
) -> Result<StatusResponse, String> {
    let form = reqwest::multipart::Form::new().text(
        "settings",
        serde_json::to_string(params).map_err(|e| e.to_string())?,
    );
    save_settings_multipart(
        format!("{}/_api/leagues/{}/settings", base(), league_url),
        form,
        waiver,
        filename,
    )
    .await
}

async fn save_settings_multipart(
    url: String,
    mut form: reqwest::multipart::Form,
    waiver: Option<bytes::Bytes>,
    filename: Option<String>,
) -> Result<StatusResponse, String> {
    if let Some(bytes) = waiver {
        form = form.part(
            "waiver",
            reqwest::multipart::Part::bytes(bytes.to_vec())
                .file_name(filename.unwrap_or_else(|| "waiver".into())),
        );
    }
    let response = with_credentials(client().post(url).multipart(form))
        .send()
        .await
        .map_err(|e| e.to_string())?;
    response_json(response).await
}

pub async fn add_tournament_to(
    tournament_url: &str,
    user_type: &str,
    user_id: &str,
) -> Result<StatusResponse, String> {
    let params = vec![
        ("user_type".into(), user_type.to_string()),
        ("user_id".into(), user_id.to_string()),
    ];
    let url = format!("{}/_api/{}/add-to", base(), tournament_url);
    post_form_status(&url, &params).await
}

pub async fn remove_tournament_to(
    tournament_url: &str,
    to_id: i32,
) -> Result<StatusResponse, String> {
    let params = vec![("to_id".into(), to_id.to_string())];
    let url = format!("{}/_api/{}/remove-to", base(), tournament_url);
    post_form_status(&url, &params).await
}

pub async fn mark_team_paid(
    tournament_url: &str,
    registration_id: u32,
    amount_paid: f64,
    paid: bool,
    payment_method: &str,
    payment_reference: &str,
    payment_notes: &str,
) -> Result<StatusResponse, String> {
    let mut params = vec![
        ("registration_id".into(), registration_id.to_string()),
        ("amount_paid".into(), amount_paid.to_string()),
        ("payment_method".into(), payment_method.to_string()),
        ("payment_reference".into(), payment_reference.to_string()),
        ("payment_notes".into(), payment_notes.to_string()),
    ];
    if paid {
        params.push(("paid".into(), "on".to_string()));
    }
    let url = format!("{}/_api/{}/mark-team-paid", base(), tournament_url);
    post_form_status(&url, &params).await
}

pub async fn mark_player_paid(
    tournament_url: &str,
    registration_id: u32,
    amount_paid: f64,
    paid: bool,
    payment_method: &str,
    payment_reference: &str,
    payment_notes: &str,
) -> Result<StatusResponse, String> {
    let mut params = vec![
        ("registration_id".into(), registration_id.to_string()),
        ("amount_paid".into(), amount_paid.to_string()),
        ("payment_method".into(), payment_method.to_string()),
        ("payment_reference".into(), payment_reference.to_string()),
        ("payment_notes".into(), payment_notes.to_string()),
    ];
    if paid {
        params.push(("paid".into(), "on".to_string()));
    }
    let url = format!("{}/_api/{}/mark-player-paid", base(), tournament_url);
    post_form_status(&url, &params).await
}

fn organizer_deregister_params(id_field: &str, id: &str, void_entry: bool) -> Vec<(String, String)> {
    let mut params = vec![(id_field.into(), id.to_string())];
    if void_entry {
        params.push(("void_entry".into(), "on".into()));
    }
    params
}

fn transfer_params(transfer_to: Option<&str>) -> Vec<(String, String)> {
    transfer_to
        .map(|recipient| vec![("transfer_to".into(), recipient.to_string())])
        .unwrap_or_default()
}

pub async fn deregister_any_team(
    tournament_url: &str,
    team_id: &str,
    void_entry: bool,
) -> Result<StatusResponse, String> {
    let url = format!("{}/_api/{}/deregister-any-team", base(), tournament_url);
    post_form_status(&url, &organizer_deregister_params("team_id", team_id, void_entry)).await
}

pub async fn deregister_any_player(
    tournament_url: &str,
    player_id: &str,
    void_entry: bool,
) -> Result<StatusResponse, String> {
    let url = format!("{}/_api/{}/deregister-any-player", base(), tournament_url);
    post_form_status(&url, &organizer_deregister_params("player_id", player_id, void_entry)).await
}

pub async fn register_player(
    tournament_url: &str,
    jersey_name: &str,
    jersey_number: &str,
    team: &str,
    waiver_legal_name_signature: &str,
) -> Result<StatusResponse, String> {
    let params = vec![
        ("jersey_name".into(), jersey_name.to_string()),
        ("jersey_number".into(), jersey_number.to_string()),
        ("team".into(), team.to_string()),
        (
            "waiver_legal_name_signature".into(),
            waiver_legal_name_signature.to_string(),
        ),
    ];
    let url = format!("{}/_api/{}/register-player", base(), tournament_url);
    post_form_status(&url, &params).await
}

pub async fn register_team(
    tournament_url: &str,
    pseudonym: &str,
    shortname: Option<&str>,
) -> Result<StatusResponse, String> {
    let mut params: Vec<(String, String)> = vec![("pseudonym".into(), pseudonym.to_string())];
    if let Some(s) = shortname {
        let trimmed = s.trim();
        if !trimmed.is_empty() {
            params.push(("shortname".into(), trimmed.to_string()));
        }
    }
    let url = format!("{}/_api/{}/register-team", base(), tournament_url);
    post_form_status(&url, &params).await
}

pub async fn deregister_player(tournament_url: &str, transfer_to: Option<&str>) -> Result<StatusResponse, String> {
    let url = format!("{}/_api/{}/deregister-player", base(), tournament_url);
    post_form_status(&url, &transfer_params(transfer_to)).await
}

pub async fn deregister_team(tournament_url: &str, transfer_to: Option<&str>) -> Result<StatusResponse, String> {
    let url = format!("{}/_api/{}/deregister-team", base(), tournament_url);
    post_form_status(&url, &transfer_params(transfer_to)).await
}

pub async fn deregister_managed_team(
    tournament_url: &str,
    team_id: &str,
    transfer_to: Option<&str>,
) -> Result<StatusResponse, String> {
    let url = format!("{}/_api/{}/deregister-team", base(), tournament_url);
    let mut params = transfer_params(transfer_to);
    params.push(("team_id".into(), team_id.into()));
    post_form_status(&url, &params).await
}

pub async fn register_player_as_to(
    tournament_url: &str,
    player_id: &str,
    team_id: Option<&str>,
    jersey_number: &str,
    jersey_name: &str,
    waiver_legal_name_signature: &str,
) -> Result<crate::types::RegisterPlayerAsToResponse, String> {
    let c = client();
    let body = serde_json::json!({
        "player_id": player_id,
        "team": team_id,
        "jersey_number": jersey_number,
        "jersey_name": jersey_name,
        "waiver_legal_name_signature": waiver_legal_name_signature,
    });
    let r = with_credentials(
        c.post(format!(
            "{}/_api/{}/register-player-as-to",
            base(),
            tournament_url
        ))
        .json(&body),
    )
    .send()
    .await
    .map_err(|e| e.to_string())?;
    response_json(r).await
}

pub async fn register_team_as_to(
    tournament_url: &str,
    team_id: &str,
    pseudonym: &str,
    shortname: Option<&str>,
) -> Result<crate::types::RegisterTeamAsToResponse, String> {
    let c = client();
    let mut body = serde_json::json!({
        "team_id": team_id,
        "pseudonym": pseudonym,
    });
    if let Some(s) = shortname {
        let trimmed = s.trim();
        if !trimmed.is_empty() {
            body["shortname"] = serde_json::Value::String(trimmed.to_string());
        }
    }
    let r = with_credentials(
        c.post(format!(
            "{}/_api/{}/register-team-as-to",
            base(),
            tournament_url
        ))
        .json(&body),
    )
    .send()
    .await
    .map_err(|e| e.to_string())?;
    response_json(r).await
}

pub async fn create_tournament(
    name: &str,
    url_slug: &str,
    league_id: Option<&str>,
) -> Result<CreateTournamentResponse, String> {
    let mut params: Vec<(String, String)> = vec![
        ("name".into(), name.to_string()),
        ("url".into(), url_slug.to_string()),
    ];
    if let Some(id) = league_id {
        params.push(("league_id".into(), id.to_string()));
    }
    let url = format!("{}/_api/create-tournament", base());
    let c = client();
    let r = with_credentials(c.post(&url).form(&params))
        .send()
        .await
        .map_err(|e| e.to_string())?;
    response_json(r).await
}

#[derive(serde::Deserialize)]
pub struct CreateLeagueResponse {
    pub success: bool,
    pub message: Option<String>,
    pub error: Option<String>,
    pub league_url: Option<String>,
}

pub async fn create_league(
    league_name: &str,
    league_url: &str,
) -> Result<CreateLeagueResponse, String> {
    let params: Vec<(String, String)> = vec![
        ("league_name".into(), league_name.to_string()),
        ("league_url".into(), league_url.to_string()),
    ];
    let url = format!("{}/_api/create-league", base());
    let c = client();
    let r = with_credentials(c.post(&url).form(&params))
        .send()
        .await
        .map_err(|e| e.to_string())?;
    response_json(r).await
}

pub async fn leagues_list(
    today: chrono::NaiveDate,
) -> Result<crate::types::LeaguesListResponse, String> {
    let c = client();
    let r = with_credentials(c.get(format!("{}/_api/leagues", base())))
        .query(&[("today", today.to_string())])
        .send()
        .await
        .map_err(|e| e.to_string())?;
    response_json(r).await
}

/// League seasons that the current user organizes (for tournament create/edit league selector).
pub async fn leagues_organized() -> Result<crate::types::LeaguesListResponse, String> {
    let c = client();
    let r = with_credentials(c.get(format!("{}/_api/leagues/organized", base())))
        .send()
        .await
        .map_err(|e| e.to_string())?;
    response_json(r).await
}

pub async fn league_detail(league_url: &str) -> Result<crate::types::LeagueDetailResponse, String> {
    let c = client();
    let r = with_credentials(c.get(format!("{}/_api/leagues/{}", base(), league_url)))
        .send()
        .await
        .map_err(|e| e.to_string())?;
    if r.status().as_u16() == 404 {
        return Err("Not found".to_string());
    }
    response_json(r).await
}

pub async fn league_results(
    league_url: &str,
    include_ribbon: bool,
) -> Result<crate::types::LeagueResultsResponse, String> {
    let c = client();
    let inc = if include_ribbon { "true" } else { "false" };
    let r = with_credentials(c.get(format!(
        "{}/_api/leagues/{}/results?include_ribbon={}",
        base(),
        league_url,
        inc
    )))
    .send()
    .await
    .map_err(|e| e.to_string())?;
    response_json(r).await
}

pub async fn league_results_team_matches(
    league_url: &str,
    team_id: &str,
) -> Result<crate::types::TeamMatchesResponse, String> {
    let c = client();
    let r = with_credentials(c.get(format!(
        "{}/_api/leagues/{}/results/team/{}",
        base(),
        league_url,
        team_id
    )))
    .send()
    .await
    .map_err(|e| e.to_string())?;
    response_json(r).await
}

pub async fn league_register_team(
    league_url: &str,
    pseudonym: &str,
    shortname: Option<&str>,
) -> Result<StatusResponse, String> {
    let mut params: Vec<(String, String)> = vec![("pseudonym".into(), pseudonym.to_string())];
    if let Some(s) = shortname {
        let trimmed = s.trim();
        if !trimmed.is_empty() {
            params.push(("shortname".into(), trimmed.to_string()));
        }
    }
    let url = format!("{}/_api/leagues/{}/register-team", base(), league_url);
    post_form_status(&url, &params).await
}

pub async fn league_register_player(
    league_url: &str,
    team: Option<&str>,
    jersey_number: &str,
    jersey_name: &str,
    waiver_legal_name_signature: &str,
) -> Result<StatusResponse, String> {
    let mut params: Vec<(String, String)> = vec![
        ("jersey_number".into(), jersey_number.to_string()),
        ("jersey_name".into(), jersey_name.to_string()),
    ];
    if let Some(t) = team {
        params.push(("team".into(), t.to_string()));
    }
    params.push((
        "waiver_legal_name_signature".into(),
        waiver_legal_name_signature.to_string(),
    ));
    let url = format!("{}/_api/leagues/{}/register-player", base(), league_url);
    post_form_status(&url, &params).await
}

/// Independently replace a tournament waiver (legacy upload API).
pub async fn upload_waiver(
    tournament_url: &str,
    bytes: Vec<u8>,
    filename: &str,
) -> Result<(), String> {
    let form = reqwest::multipart::Form::new().part(
        "waiver",
        reqwest::multipart::Part::bytes(bytes).file_name(filename.to_string()),
    );
    let c = client();
    let url = format!("{}/_api/{}/upload-waiver", base(), tournament_url);
    let r = with_credentials(c.post(url).multipart(form))
        .send()
        .await
        .map_err(|e| e.to_string())?;
    if !r.status().is_success() {
        let status = r.status();
        let text = r.text().await.unwrap_or_default();
        return Err(format!("{}: {}", status, text));
    }
    Ok(())
}

/// Upload or replace the league waiver PDF (organizers only).
pub async fn league_upload_waiver(
    league_url: &str,
    bytes: Vec<u8>,
    filename: &str,
) -> Result<(), String> {
    let form = reqwest::multipart::Form::new().part(
        "waiver",
        reqwest::multipart::Part::bytes(bytes).file_name(filename.to_string()),
    );
    let c = client();
    let url = format!("{}/_api/leagues/{}/upload-waiver", base(), league_url);
    let r = with_credentials(c.post(url).multipart(form))
        .send()
        .await
        .map_err(|e| e.to_string())?;
    if !r.status().is_success() {
        let status = r.status();
        let text = r.text().await.unwrap_or_default();
        return Err(format!("{}: {}", status, text));
    }
    Ok(())
}

pub async fn league_deregister_team(league_url: &str, transfer_to: Option<&str>) -> Result<StatusResponse, String> {
    let url = format!("{}/_api/leagues/{}/deregister-team", base(), league_url);
    post_form_status(&url, &transfer_params(transfer_to)).await
}

pub async fn league_deregister_player(league_url: &str, transfer_to: Option<&str>) -> Result<StatusResponse, String> {
    let url = format!("{}/_api/leagues/{}/deregister-player", base(), league_url);
    post_form_status(&url, &transfer_params(transfer_to)).await
}

pub async fn get_my_player_registration_league(
    league_url: &str,
) -> Result<MyPlayerRegistrationResponse, String> {
    let c = client();
    let r = with_credentials(c.get(format!(
        "{}/_api/leagues/{}/registrations/player/me",
        base(),
        league_url
    )))
    .send()
    .await
    .map_err(|e| e.to_string())?;
    response_json(r).await
}

pub async fn update_my_player_registration_league(
    league_url: &str,
    req: &UpdatePlayerRegistrationRequest,
) -> Result<(), String> {
    let c = client();
    let r = with_credentials(
        c.put(format!(
            "{}/_api/leagues/{}/registrations/player/me",
            base(),
            league_url
        ))
        .json(req),
    )
    .send()
    .await
    .map_err(|e| e.to_string())?;

    let data: Value = response_json(r).await?;
    if data.get("success").and_then(|v| v.as_bool()) == Some(true) {
        Ok(())
    } else {
        Err(data
            .get("error")
            .and_then(|v| v.as_str())
            .unwrap_or("Unknown error")
            .to_string())
    }
}

pub async fn get_my_team_registration_league(
    league_url: &str,
) -> Result<MyTeamRegistrationResponse, String> {
    let c = client();
    let r = with_credentials(c.get(format!(
        "{}/_api/leagues/{}/registrations/team/me",
        base(),
        league_url
    )))
    .send()
    .await
    .map_err(|e| e.to_string())?;
    response_json(r).await
}

pub async fn update_my_team_registration_league(
    league_url: &str,
    req: &UpdateTeamRegistrationRequest,
) -> Result<(), String> {
    let c = client();
    let r = with_credentials(
        c.put(format!(
            "{}/_api/leagues/{}/registrations/team/me",
            base(),
            league_url
        ))
        .json(req),
    )
    .send()
    .await
    .map_err(|e| e.to_string())?;

    let data: Value = response_json(r).await?;
    if data.get("success").and_then(|v| v.as_bool()) == Some(true) {
        Ok(())
    } else {
        Err(data
            .get("error")
            .and_then(|v| v.as_str())
            .unwrap_or("Unknown error")
            .to_string())
    }
}

pub async fn add_league_to(
    league_url: &str,
    user_type: &str,
    user_id: &str,
) -> Result<StatusResponse, String> {
    let params = vec![
        ("user_type".into(), user_type.to_string()),
        ("user_id".into(), user_id.to_string()),
    ];
    let url = format!("{}/_api/leagues/{}/add-to", base(), league_url);
    post_form_status(&url, &params).await
}

pub async fn remove_league_to(league_url: &str, to_id: i32) -> Result<StatusResponse, String> {
    let params = vec![("to_id".into(), to_id.to_string())];
    let url = format!("{}/_api/leagues/{}/remove-to", base(), league_url);
    post_form_status(&url, &params).await
}

pub async fn league_manage(
    league_url: &str,
    search: &str,
    search_type: &str,
) -> Result<crate::types::TournamentManageResponse, String> {
    let c = client();
    let mut url = format!("{}/_api/leagues/{}/manage", base(), league_url);
    if !search.is_empty() || !search_type.is_empty() {
        let st = if search_type.is_empty() {
            "both"
        } else {
            search_type
        };
        url = format!("{}?search={}&type={}", url, urlencoding::encode(search), st);
    }
    let r = with_credentials(c.get(url))
        .send()
        .await
        .map_err(|e| e.to_string())?;
    response_json(r).await
}

pub async fn league_mark_team_paid(
    league_url: &str,
    registration_id: u32,
    amount: f64,
    paid: bool,
    payment_method: &str,
    payment_reference: &str,
    payment_notes: &str,
) -> Result<StatusResponse, String> {
    let mut params: Vec<(String, String)> = vec![
        ("registration_id".into(), registration_id.to_string()),
        ("amount_paid".into(), amount.to_string()),
        ("payment_method".into(), payment_method.to_string()),
        ("payment_reference".into(), payment_reference.to_string()),
        ("payment_notes".into(), payment_notes.to_string()),
    ];
    if paid {
        params.push(("paid".into(), "on".to_string()));
    }
    let url = format!("{}/_api/leagues/{}/mark-team-paid", base(), league_url);
    post_form_status(&url, &params).await
}

pub async fn league_mark_player_paid(
    league_url: &str,
    registration_id: u32,
    amount: f64,
    paid: bool,
    payment_method: &str,
    payment_reference: &str,
    payment_notes: &str,
) -> Result<StatusResponse, String> {
    let mut params: Vec<(String, String)> = vec![
        ("registration_id".into(), registration_id.to_string()),
        ("amount_paid".into(), amount.to_string()),
        ("payment_method".into(), payment_method.to_string()),
        ("payment_reference".into(), payment_reference.to_string()),
        ("payment_notes".into(), payment_notes.to_string()),
    ];
    if paid {
        params.push(("paid".into(), "on".to_string()));
    }
    let url = format!("{}/_api/leagues/{}/mark-player-paid", base(), league_url);
    post_form_status(&url, &params).await
}

pub async fn league_deregister_any_team(
    league_url: &str,
    team_id: &str,
    void_entry: bool,
) -> Result<StatusResponse, String> {
    let url = format!("{}/_api/leagues/{}/deregister-any-team", base(), league_url);
    post_form_status(&url, &organizer_deregister_params("team_id", team_id, void_entry)).await
}

pub async fn league_deregister_any_player(
    league_url: &str,
    player_id: &str,
    void_entry: bool,
) -> Result<StatusResponse, String> {
    let url = format!("{}/_api/leagues/{}/deregister-any-player", base(), league_url);
    post_form_status(&url, &organizer_deregister_params("player_id", player_id, void_entry)).await
}

pub async fn league_update_settings(
    league_url: &str,
    params: &std::collections::HashMap<String, serde_json::Value>,
) -> Result<StatusResponse, String> {
    let c = client();
    let url = format!("{}/_api/leagues/{}/settings", base(), league_url);
    let r = with_credentials(c.post(&url).json(params))
        .send()
        .await
        .map_err(|e| e.to_string())?;
    response_json(r).await
}

pub async fn create_league_penalty_type(
    league_url: &str,
    name: &str,
    color: Option<&str>,
    desc: Option<&str>,
) -> Result<CreatePenaltyTypeResponse, String> {
    let c = client();
    let body = serde_json::json!({
        "name": name,
        "color": color,
        "desc": desc
    });
    let r = with_credentials(
        c.post(format!(
            "{}/_api/leagues/{}/penalty-types",
            base(),
            league_url
        ))
        .json(&body),
    )
    .send()
    .await
    .map_err(|e| e.to_string())?;
    response_json(r).await
}

pub async fn update_league_penalty_type(
    league_url: &str,
    pt_id: i32,
    name: Option<&str>,
    color: Option<&str>,
    desc: Option<&str>,
) -> Result<Value, String> {
    let c = client();
    let mut body = serde_json::Map::new();
    if let Some(n) = name {
        body.insert("name".to_string(), serde_json::json!(n));
    }
    if let Some(c_val) = color {
        body.insert("color".to_string(), serde_json::json!(c_val));
    }
    if let Some(d) = desc {
        body.insert("desc".to_string(), serde_json::json!(d));
    }
    let r = with_credentials(
        c.patch(format!(
            "{}/_api/leagues/{}/penalty-types/{}",
            base(),
            league_url,
            pt_id
        ))
        .json(&body),
    )
    .send()
    .await
    .map_err(|e| e.to_string())?;
    response_json(r).await
}

pub async fn delete_league_penalty_type(league_url: &str, pt_id: i32) -> Result<Value, String> {
    let c = client();
    let r = with_credentials(c.delete(format!(
        "{}/_api/leagues/{}/penalty-types/{}",
        base(),
        league_url,
        pt_id
    )))
    .send()
    .await
    .map_err(|e| e.to_string())?;
    response_json(r).await
}

pub async fn delete_tournament(
    tournament_url: &str,
    confirm_url: &str,
) -> Result<StatusResponse, String> {
    let params: Vec<(String, String)> = vec![("confirm_url".into(), confirm_url.to_string())];
    let url = format!("{}/_api/{}/delete", base(), tournament_url);
    let c = client();
    let r = with_credentials(c.post(&url).form(&params))
        .send()
        .await
        .map_err(|e| e.to_string())?;
    response_json(r).await
}

pub async fn delete_league(league_url: &str, confirm_url: &str) -> Result<StatusResponse, String> {
    let params: Vec<(String, String)> = vec![("confirm_url".into(), confirm_url.to_string())];
    let url = format!("{}/_api/leagues/{}/delete", base(), league_url);
    let c = client();
    let r = with_credentials(c.post(&url).form(&params))
        .send()
        .await
        .map_err(|e| e.to_string())?;
    response_json(r).await
}

pub async fn tournament_manage(
    tournament_url: &str,
    search: &str,
    search_type: &str,
) -> Result<TournamentManageResponse, String> {
    let c = client();
    let mut url = format!("{}/_api/tournaments/{}/manage", base(), tournament_url);
    if !search.is_empty() || !search_type.is_empty() {
        let st = if search_type.is_empty() {
            "both"
        } else {
            search_type
        };
        url = format!("{}?search={}&type={}", url, urlencoding::encode(search), st);
    }
    let r = with_credentials(c.get(url))
        .send()
        .await
        .map_err(|e| e.to_string())?;
    response_json(r).await
}

pub async fn tournament_bracket(tournament_url: &str) -> Result<BracketLayoutResponse, String> {
    let c = client();
    let r = with_credentials(c.get(format!(
        "{}/_api/tournaments/{}/bracket",
        base(),
        tournament_url
    )))
    .send()
    .await
    .map_err(|e| e.to_string())?;
    if r.status().as_u16() == 403 {
        return Err("Bracket is not available".to_string());
    }
    if r.status().as_u16() == 404 {
        return Err("Not found".to_string());
    }
    response_json(r).await
}

/// Playable matches (+ TO pickers) for the bracket diagram.
pub async fn tournament_bracket_matches(
    tournament_url: &str,
) -> Result<BracketMatchesResponse, String> {
    let c = client();
    let r = with_credentials(c.get(format!(
        "{}/_api/tournaments/{}/bracket-matches",
        base(),
        tournament_url
    )))
    .send()
    .await
    .map_err(|e| e.to_string())?;
    if r.status().as_u16() == 403 {
        return Err("Bracket is not available".to_string());
    }
    if r.status().as_u16() == 404 {
        return Err("Not found".to_string());
    }
    response_json(r).await
}

/// Delete one legacy image-bracket by index (TO only). Returns updated bracket payload.
pub async fn delete_legacy_bracket(
    tournament_url: &str,
    index: usize,
) -> Result<BracketLayoutResponse, String> {
    let c = client();
    let r = with_credentials(c.delete(format!(
        "{}/_api/tournaments/{}/legacy-brackets/{}",
        base(),
        tournament_url,
        index
    )))
    .send()
    .await
    .map_err(|e| e.to_string())?;
    response_json(r).await
}

/// Delete all legacy image-brackets for a tournament (TO only).
pub async fn clear_legacy_brackets(tournament_url: &str) -> Result<BracketLayoutResponse, String> {
    let c = client();
    let r = with_credentials(c.delete(format!(
        "{}/_api/tournaments/{}/legacy-brackets",
        base(),
        tournament_url
    )))
    .send()
    .await
    .map_err(|e| e.to_string())?;
    response_json(r).await
}

/// Set whether the bracket is visible to non-TOs (TO only).
#[derive(Clone, Debug, serde::Deserialize)]
pub struct SetBracketPublishedResponse {
    pub success: bool,
    pub bracket_published: bool,
}

pub async fn set_bracket_published(
    tournament_url: &str,
    published: bool,
) -> Result<SetBracketPublishedResponse, String> {
    let c = client();
    let body = serde_json::json!({ "published": published });
    let r = with_credentials(
        c.put(format!(
            "{}/_api/tournaments/{}/bracket-published",
            base(),
            tournament_url
        ))
        .json(&body),
    )
    .send()
    .await
    .map_err(|e| e.to_string())?;
    response_json(r).await
}

/// Persist bracket canvas state (match placements + annotations) for a tournament (TO only).
pub async fn save_bracket_placements(
    tournament_url: &str,
    placements: &[serde_json::Value],
    texts: &[serde_json::Value],
    labeled_teams: &[serde_json::Value],
    images: &[serde_json::Value],
    clear_missing: bool,
) -> Result<BracketLayoutResponse, String> {
    let c = client();
    let body = serde_json::json!({
        "placements": placements,
        "texts": texts,
        "labeled_teams": labeled_teams,
        "images": images,
        "clear_missing": clear_missing,
    });
    let r = with_credentials(c.put(format!(
        "{}/_api/tournaments/{}/bracket-placements",
        base(),
        tournament_url
    )))
    .json(&body)
    .send()
    .await
    .map_err(|e| e.to_string())?;
    response_json(r).await
}

pub async fn add_bracket_text(
    tournament_url: &str,
    x_pos: f64,
    y_pos: f64,
) -> Result<BracketLayoutResponse, String> {
    let c = client();
    let body = serde_json::json!({ "text": "Text", "x_pos": x_pos, "y_pos": y_pos, "size": 18.0 });
    let r = with_credentials(c.post(format!(
        "{}/_api/tournaments/{}/bracket-elements/text",
        base(),
        tournament_url
    )))
    .json(&body)
    .send()
    .await
    .map_err(|e| e.to_string())?;
    response_json(r).await
}

pub async fn add_bracket_labeled_team(
    tournament_url: &str,
    x_pos: f64,
    y_pos: f64,
) -> Result<BracketLayoutResponse, String> {
    add_bracket_labeled_team_with(tournament_url, x_pos, y_pos, "", "LABEL").await
}

/// Create a labeled-team element bound to `team` (e.g. `Match::winner`) in `kind` mode.
pub async fn add_bracket_labeled_team_with(
    tournament_url: &str,
    x_pos: f64,
    y_pos: f64,
    team: &str,
    kind: &str,
) -> Result<BracketLayoutResponse, String> {
    let c = client();
    let body = serde_json::json!({
        "label": "Label",
        "team": team,
        "kind": kind,
        "x_pos": x_pos,
        "y_pos": y_pos
    });
    let r = with_credentials(c.post(format!(
        "{}/_api/tournaments/{}/bracket-elements/labeled-team",
        base(),
        tournament_url
    )))
    .json(&body)
    .send()
    .await
    .map_err(|e| e.to_string())?;
    response_json(r).await
}

pub async fn add_bracket_image_element(
    tournament_url: &str,
    image_path: &str,
    x_pos: f64,
    y_pos: f64,
    width: f64,
    height: f64,
) -> Result<BracketLayoutResponse, String> {
    let c = client();
    let body = serde_json::json!({
        "image": image_path,
        "x_pos": x_pos,
        "y_pos": y_pos,
        "width": width,
        "height": height,
    });
    let r = with_credentials(c.post(format!(
        "{}/_api/tournaments/{}/bracket-elements/image",
        base(),
        tournament_url
    )))
    .json(&body)
    .send()
    .await
    .map_err(|e| e.to_string())?;
    response_json(r).await
}

pub async fn convert_labeled_team_port(
    tournament_url: &str,
    element_id: &str,
    mode: &str,
) -> Result<BracketLayoutResponse, String> {
    let c = client();
    let body = serde_json::json!({ "mode": mode });
    let r = with_credentials(c.post(format!(
        "{}/_api/tournaments/{}/bracket-elements/labeled-team/{}/convert",
        base(),
        tournament_url,
        element_id
    )))
    .json(&body)
    .send()
    .await
    .map_err(|e| e.to_string())?;
    response_json(r).await
}

/// Place a single match on the bracket canvas (TO only).
pub async fn add_bracket_placement(
    tournament_url: &str,
    match_uuid: &str,
    x_pos: f64,
    y_pos: f64,
) -> Result<BracketLayoutResponse, String> {
    let c = client();
    let body = serde_json::json!({
        "match": match_uuid,
        "x_pos": x_pos,
        "y_pos": y_pos,
    });
    let r = with_credentials(c.post(format!(
        "{}/_api/tournaments/{}/bracket-placements/add",
        base(),
        tournament_url
    )))
    .json(&body)
    .send()
    .await
    .map_err(|e| e.to_string())?;
    response_json(r).await
}

/// Toggle a bracket input between LABEL and NET (TO only).
pub async fn convert_bracket_port(
    tournament_url: &str,
    match_uuid: &str,
    side: &str,
    mode: &str,
) -> Result<BracketLayoutResponse, String> {
    let c = client();
    let body = serde_json::json!({
        "match": match_uuid,
        "side": side,
        "mode": mode,
    });
    let r = with_credentials(c.post(format!(
        "{}/_api/tournaments/{}/bracket-placements/convert-port",
        base(),
        tournament_url
    )))
    .json(&body)
    .send()
    .await
    .map_err(|e| e.to_string())?;
    response_json(r).await
}

pub async fn results(
    tournament_url: &str,
    include_ribbon: bool,
) -> Result<ResultsResponse, String> {
    let c = client();
    let url = format!(
        "{}/_api/tournaments/{}/results?include_ribbon={}",
        base(),
        tournament_url,
        include_ribbon
    );
    let r = with_credentials(c.get(&url))
        .send()
        .await
        .map_err(|e| e.to_string())?;
    if r.status().as_u16() == 404 {
        return Err("Not found".to_string());
    }
    response_json(r).await
}

pub async fn results_team_matches(
    tournament_url: &str,
    team_id: &str,
) -> Result<crate::types::TeamMatchesResponse, String> {
    let c = client();
    let url = format!(
        "{}/_api/tournaments/{}/results/team/{}",
        base(),
        tournament_url,
        urlencoding::encode(team_id)
    );
    let r = with_credentials(c.get(&url))
        .send()
        .await
        .map_err(|e| e.to_string())?;
    if r.status().as_u16() == 404 {
        return Err("Not found".to_string());
    }
    response_json(r).await
}

pub async fn match_detail(
    tournament_url: &str,
    match_id: Option<&str>,
    match_name: Option<&str>,
) -> Result<MatchDetailResponse, String> {
    let c = client();
    let mut req = c.get(format!(
        "{}/_api/tournaments/{}/match",
        base(),
        tournament_url
    ));
    if let Some(id) = match_id {
        req = req.query(&[("id", id)]);
    } else if let Some(name) = match_name {
        req = req.query(&[("name", name)]);
    } else {
        return Err("id or name required".to_string());
    }
    let r = with_credentials(req)
        .send()
        .await
        .map_err(|e| e.to_string())?;
    if r.status().as_u16() == 404 {
        return Err("Match not found".to_string());
    }
    response_json(r).await
}

pub async fn players_list(search: &str, page: u32) -> Result<PlayersListResponse, String> {
    let c = client();
    let mut req = c
        .get(format!("{}/_api/players", base()))
        .query(&[("page", page)]);
    if !search.is_empty() {
        req = req.query(&[("search", search)]);
    }
    let r = with_credentials(req)
        .send()
        .await
        .map_err(|e| e.to_string())?;
    response_json(r).await
}

pub async fn player_profile(player_id: &str) -> Result<PlayerProfileResponse, String> {
    let c = client();
    let r = with_credentials(c.get(format!("{}/_api/players/{}", base(), player_id)))
        .send()
        .await
        .map_err(|e| e.to_string())?;
    if r.status().as_u16() == 404 {
        return Err("Not found".to_string());
    }
    response_json(r).await
}

pub async fn teams_list(search: &str) -> Result<TeamsListResponse, String> {
    let c = client();
    let mut req = c.get(format!("{}/_api/teams", base()));
    if !search.is_empty() {
        req = req.query(&[("search", search)]);
    }
    let r = with_credentials(req)
        .send()
        .await
        .map_err(|e| e.to_string())?;
    response_json(r).await
}

pub async fn team_profile(team_id: &str) -> Result<TeamProfileResponse, String> {
    let c = client();
    let r = with_credentials(c.get(format!("{}/_api/teams/{}", base(), team_id)))
        .send()
        .await
        .map_err(|e| e.to_string())?;
    if r.status().as_u16() == 404 {
        return Err("Not found".to_string());
    }
    response_json(r).await
}

/// Players registered for a team in an event (public). Load on demand for dropdown.
pub async fn team_registration_players(
    team_id: &str,
    event: &str,
) -> Result<Vec<crate::types::TournamentPlayerItem>, String> {
    let c = client();
    let url = format!(
        "{}/_api/teams/{}/players?event={}",
        base(),
        urlencoding::encode(team_id),
        urlencoding::encode(event)
    );
    let r = with_credentials(c.get(&url))
        .send()
        .await
        .map_err(|e| e.to_string())?;
    if r.status().as_u16() == 404 {
        return Err("Not found".to_string());
    }
    response_json(r).await
}

pub async fn stones_list() -> Result<StonesResponse, String> {
    let c = client();
    let r = with_credentials(c.get(format!("{}/_api/stones", base())))
        .send()
        .await
        .map_err(|e| e.to_string())?;
    response_json(r).await
}

pub async fn server_time() -> Result<ServerTimeResponse, String> {
    let c = client();
    let r = with_credentials(c.get(format!("{}/_api/server-time", base())))
        .send()
        .await
        .map_err(|e| e.to_string())?;
    response_json(r).await
}

pub async fn scoreboard_state(
    tournament_url: &str,
    field_name: &str,
    tz_offset_minutes: i64,
) -> Result<ScoreboardStateResponse, String> {
    let c = client();
    let tz_offset_minutes = tz_offset_minutes.to_string();
    let r = with_credentials(c.get(format!("{}/_api/scoreboard-state", base())).query(&[
        ("tournament", tournament_url),
        ("field", field_name),
        ("tz_offset_minutes", tz_offset_minutes.as_str()),
    ]))
    .send()
    .await
    .map_err(|e| e.to_string())?;
    response_json(r).await
}

pub async fn fetch_bytes(url: &str) -> Result<Vec<u8>, String> {
    let c = client();
    let r = with_credentials(c.get(url))
        .send()
        .await
        .map_err(|e| e.to_string())?;
    if !r.status().is_success() {
        return Err(format!("Failed to fetch bytes: {}", r.status()));
    }
    let bytes = r.bytes().await.map_err(|e| e.to_string())?;
    Ok(bytes.to_vec())
}

pub async fn get_injury(player_id: &str, injury_id: u32) -> Result<PlayerInjury, String> {
    let c = client();
    let r = with_credentials(c.get(format!(
        "{}/_api/players/{}/injuries/{}",
        base(),
        player_id,
        injury_id
    )))
    .send()
    .await
    .map_err(|e| e.to_string())?;
    response_json(r).await
}

pub async fn create_injury(
    player_id: &str,
    req: &serde_json::Value,
) -> Result<PlayerInjury, String> {
    let c = client();
    let r = with_credentials(
        c.post(format!("{}/_api/players/{}/injuries", base(), player_id))
            .json(req),
    )
    .send()
    .await
    .map_err(|e| e.to_string())?;

    response_json(r).await
}

pub async fn update_injury(
    player_id: &str,
    injury_id: u32,
    req: &serde_json::Value,
) -> Result<PlayerInjury, String> {
    let c = client();
    let r = with_credentials(
        c.put(format!(
            "{}/_api/players/{}/injuries/{}",
            base(),
            player_id,
            injury_id
        ))
        .json(req),
    )
    .send()
    .await
    .map_err(|e| e.to_string())?;

    response_json(r).await
}

pub async fn delete_injury(player_id: &str, injury_id: u32) -> Result<(), String> {
    let c = client();
    let r = with_credentials(c.delete(format!(
        "{}/_api/players/{}/injuries/{}",
        base(),
        player_id,
        injury_id
    )))
    .send()
    .await
    .map_err(|e| e.to_string())?;

    let data: Value = response_json(r).await?;
    if data.get("success").and_then(|v| v.as_bool()) == Some(true) {
        Ok(())
    } else {
        Err(data
            .get("error")
            .and_then(|v| v.as_str())
            .unwrap_or("Unknown error")
            .to_string())
    }
}

pub async fn match_state(tournament_url: &str, match_id: &str) -> Result<Value, String> {
    let c = client();
    let r = with_credentials(c.get(format!(
        "{}/_api/tournaments/{}/match-state?match_id={}",
        base(),
        tournament_url,
        match_id
    )))
    .send()
    .await
    .map_err(|e| e.to_string())?;
    response_json(r).await
}

#[allow(dead_code)]
pub async fn set_match_status(
    tournament_url: &str,
    match_id: &str,
    status: &str,
) -> Result<Value, String> {
    let c = client();
    let body = serde_json::json!({ "match_id": match_id, "status": status });
    let r = with_credentials(
        c.post(format!(
            "{}/_api/{}/match-actions/set-status",
            base(),
            tournament_url
        ))
        .json(&body),
    )
    .send()
    .await
    .map_err(|e| e.to_string())?;
    let data: Value = response_json(r).await?;
    let success = data
        .get("success")
        .and_then(|v| v.as_bool())
        .unwrap_or(false);
    if !success {
        return Err(data
            .get("error")
            .and_then(|v| v.as_str())
            .unwrap_or("Request failed")
            .to_string());
    }
    Ok(data)
}

pub async fn add_point(
    tournament_url: &str,
    match_id: &str,
    set_number: u32,
    timestamp_ms: Option<u64>,
    stones_at_start: Option<u32>,
) -> Result<Value, String> {
    let c = client();
    let body = serde_json::json!({
        "match_id": match_id,
        "set_number": set_number,
        "timestamp": timestamp_ms,
        "stones_at_start": stones_at_start,
    });
    let r = with_credentials(
        c.post(format!(
            "{}/_api/{}/match-actions/add-point",
            base(),
            tournament_url
        ))
        .json(&body),
    )
    .send()
    .await
    .map_err(|e| e.to_string())?;
    let data: Value = response_json(r).await?;
    let success = data
        .get("success")
        .and_then(|v| v.as_bool())
        .unwrap_or(false);
    if !success {
        return Err(data
            .get("error")
            .and_then(|v| v.as_str())
            .unwrap_or("Request failed")
            .to_string());
    }
    Ok(data)
}

pub async fn update_point(
    tournament_url: &str,
    point_id: &str,
    data: &serde_json::Value,
) -> Result<Value, String> {
    let c = client();
    let mut body = serde_json::Map::new();
    body.insert(
        "point_id".to_string(),
        serde_json::Value::String(point_id.to_string()),
    );
    if let Some(obj) = data.as_object() {
        for (k, v) in obj {
            body.insert(k.clone(), v.clone());
        }
    }
    let r = with_credentials(
        c.post(format!(
            "{}/_api/{}/match-actions/update-point",
            base(),
            tournament_url
        ))
        .json(&body),
    )
    .send()
    .await
    .map_err(|e| e.to_string())?;
    let resp: Value = response_json(r).await?;
    let success = resp
        .get("success")
        .and_then(|v| v.as_bool())
        .unwrap_or(false);
    if !success {
        return Err(resp
            .get("error")
            .and_then(|v| v.as_str())
            .unwrap_or("Request failed")
            .to_string());
    }
    Ok(resp)
}

pub async fn delete_point(tournament_url: &str, point_id: &str) -> Result<Value, String> {
    let c = client();
    let body = serde_json::json!({ "point_id": point_id });
    let r = with_credentials(
        c.post(format!(
            "{}/_api/{}/match-actions/delete-point",
            base(),
            tournament_url
        ))
        .json(&body),
    )
    .send()
    .await
    .map_err(|e| e.to_string())?;
    response_json(r).await
}

pub async fn get_point_notes(
    tournament_url: &str,
    match_id: &str,
    point_id: &str,
) -> Result<Value, String> {
    let c = client();
    let url = format!(
        "{}/_api/{}/get-point-notes?match_id={}&point_id={}",
        base(),
        tournament_url,
        urlencoding::encode(match_id),
        urlencoding::encode(point_id),
    );
    let r = with_credentials(c.get(url))
        .send()
        .await
        .map_err(|e| e.to_string())?;
    response_json(r).await
}

/// Get selection notes for a team and selected player IDs (start-match page).
/// Uses credentials so the backend @login_required sees the session.
pub async fn get_selection_notes(
    tournament_url: &str,
    match_id: &str,
    team: &str,
    player_ids: &str,
) -> Result<Value, String> {
    let c = client();
    let url = format!(
        "{}/_api/{}/get-selection-notes?match_id={}&team={}&player_ids={}",
        base(),
        tournament_url,
        urlencoding::encode(match_id),
        urlencoding::encode(team),
        urlencoding::encode(player_ids),
    );
    let r = with_credentials(c.get(url))
        .send()
        .await
        .map_err(|e| e.to_string())?;
    response_json(r).await
}

pub async fn add_point_note(
    tournament_url: &str,
    match_id: &str,
    point_id: &str,
    text: &str,
    target: &str,
    player_id: Option<&str>,
    penalty_type_id: Option<i32>,
) -> Result<Value, String> {
    let c = client();
    let body = serde_json::json!({
        "match_id": match_id,
        "point_id": point_id,
        "text": text,
        "target": target,
        "player_id": player_id,
        "penalty_type_id": penalty_type_id,
    });
    let r = with_credentials(
        c.post(format!("{}/_api/{}/add-point-note", base(), tournament_url))
            .json(&body),
    )
    .send()
    .await
    .map_err(|e| e.to_string())?;
    let data: Value = response_json(r).await?;
    let success = data
        .get("success")
        .and_then(|v| v.as_bool())
        .unwrap_or(false);
    if !success {
        return Err(data
            .get("error")
            .and_then(|v| v.as_str())
            .unwrap_or("Request failed")
            .to_string());
    }
    Ok(data)
}

/// Set the single point note (target=match) for a point. Replaces any existing one. Pass empty text to clear.
pub async fn set_point_note(
    tournament_url: &str,
    match_id: &str,
    point_id: &str,
    text: &str,
) -> Result<Value, String> {
    let c = client();
    let body = serde_json::json!({
        "match_id": match_id,
        "point_id": point_id,
        "text": text,
    });
    let r = with_credentials(
        c.post(format!("{}/_api/{}/set-point-note", base(), tournament_url))
            .json(&body),
    )
    .send()
    .await
    .map_err(|e| e.to_string())?;
    let data: Value = response_json(r).await?;
    let success = data
        .get("success")
        .and_then(|v| v.as_bool())
        .unwrap_or(false);
    if !success {
        return Err(data
            .get("error")
            .and_then(|v| v.as_str())
            .unwrap_or("Request failed")
            .to_string());
    }
    Ok(data)
}

pub async fn update_stones(
    tournament_url: &str,
    match_id: &str,
    stones_remaining: u32,
) -> Result<Value, String> {
    let c = client();
    let body = serde_json::json!({
        "match_id": match_id,
        "stones_remaining": stones_remaining,
    });
    let r = with_credentials(
        c.post(format!(
            "{}/_api/{}/match-actions/update-stones",
            base(),
            tournament_url
        ))
        .json(&body),
    )
    .send()
    .await
    .map_err(|e| e.to_string())?;
    let data: Value = response_json(r).await?;
    let success = data
        .get("success")
        .and_then(|v| v.as_bool())
        .unwrap_or(false);
    if !success {
        return Err(data
            .get("error")
            .and_then(|v| v.as_str())
            .unwrap_or("Request failed")
            .to_string());
    }
    Ok(data)
}

/// Explicit manual correction. Retain this exact body when offering a retry.
pub async fn correct_stones(tournament_url: &str, body: &Value) -> Result<Value, String> {
    let r = with_credentials(
        client()
            .post(format!(
                "{}/_api/{}/match-actions/update-stones",
                base(),
                tournament_url
            ))
            .json(body),
    )
    .send()
    .await
    .map_err(|e| e.to_string())?;
    let data: Value = response_json(r).await?;
    if !data
        .get("success")
        .and_then(Value::as_bool)
        .unwrap_or(false)
    {
        return Err(data
            .get("error")
            .and_then(Value::as_str)
            .unwrap_or("Could not save stone count")
            .to_string());
    }
    Ok(data)
}

/// Upload a single bracket image as raw bytes and return its relative static path.
#[cfg(target_arch = "wasm32")]
pub async fn upload_bracket_image_bytes(
    tournament_url: &str,
    bracket_index: u32,
    filename: &str,
    bytes: bytes::Bytes,
) -> Result<String, String> {
    let c = client();
    let r = with_credentials(
        c.post(format!(
            "{}/_api/tournaments/{}/bracket-upload-bytes",
            base(),
            tournament_url
        ))
        .query(&[
            ("bracket_index", bracket_index.to_string()),
            ("filename", filename.to_string()),
        ])
        .body(bytes),
    )
    .send()
    .await
    .map_err(|e| e.to_string())?;
    let v: serde_json::Value = response_json(r).await?;
    if v.get("success").and_then(|v| v.as_bool()).unwrap_or(false) {
        if let Some(path) = v.get("path").and_then(|v| v.as_str()) {
            Ok(path.to_string())
        } else {
            Err("Upload succeeded but no path returned".to_string())
        }
    } else {
        Err(v
            .get("error")
            .and_then(|v| v.as_str())
            .unwrap_or("Failed to upload bracket image")
            .to_string())
    }
}

pub async fn update_field(
    tournament_url: &str,
    field_id: u32,
    req: &UpdateFieldRequest,
) -> Result<(), String> {
    let c = client();
    let r = with_credentials(
        c.put(format!(
            "{}/_api/tournaments/{}/fields/{}",
            base(),
            tournament_url,
            field_id
        ))
        .json(req),
    )
    .send()
    .await
    .map_err(|e| e.to_string())?;

    let data: Value = response_json(r).await?;
    if data.get("success").and_then(|v| v.as_bool()) == Some(true) {
        Ok(())
    } else {
        Err(data
            .get("error")
            .and_then(|v| v.as_str())
            .unwrap_or("Unknown error")
            .to_string())
    }
}

#[allow(dead_code)]
pub async fn tags_list(tournament_url: &str) -> Result<TagsListResponse, String> {
    let c = client();
    let r = with_credentials(c.get(format!(
        "{}/_api/tournaments/{}/tags",
        base(),
        tournament_url
    )))
    .send()
    .await
    .map_err(|e| e.to_string())?;
    response_json(r).await
}

pub async fn markdown_page(slug: &str) -> Result<MarkdownPageResponse, String> {
    let c = client();
    let r = with_credentials(c.get(format!("{}/_api/markdown/{}", base(), slug)))
        .send()
        .await
        .map_err(|e| e.to_string())?;
    response_json(r).await
}

pub async fn render_markdown(markdown: &str) -> Result<String, String> {
    let c = client();
    let r = with_credentials(
        c.post(format!("{}/_api/render-markdown", base()))
            .json(&serde_json::json!({ "markdown": markdown })),
    )
    .send()
    .await
    .map_err(|e| e.to_string())?;
    let res: RenderMarkdownResponse = response_json(r).await?;
    Ok(res.html)
}

pub async fn google_choose_account_type_info() -> Result<GoogleChooseAccountTypeResponse, String> {
    let c = client();
    let r = with_credentials(c.get(format!("{}/_api/google/choose-account-type", base())))
        .send()
        .await
        .map_err(|e| e.to_string())?;
    response_json(r).await
}

pub async fn google_choose_account_type(
    req: &GoogleChooseAccountTypeRequest,
) -> Result<(), String> {
    let c = client();
    let r = with_credentials(
        c.post(format!("{}/_api/google/choose-account-type", base()))
            .json(req),
    )
    .send()
    .await
    .map_err(|e| e.to_string())?;
    let data: Value = response_json(r).await?;
    if data.get("ok").and_then(|v| v.as_bool()) == Some(true) {
        Ok(())
    } else {
        Err(data
            .get("error")
            .and_then(|v| v.as_str())
            .unwrap_or("Unknown error")
            .to_string())
    }
}

pub async fn google_complete_profile_info() -> Result<GoogleCompleteProfileResponse, String> {
    let c = client();
    let r = with_credentials(c.get(format!("{}/_api/google/complete-profile", base())))
        .send()
        .await
        .map_err(|e| e.to_string())?;
    response_json(r).await
}

pub async fn google_complete_profile(req: &GoogleCompleteProfileRequest) -> Result<(), String> {
    let c = client();
    let r = with_credentials(
        c.post(format!("{}/_api/google/complete-profile", base()))
            .json(req),
    )
    .send()
    .await
    .map_err(|e| e.to_string())?;
    let data: Value = response_json(r).await?;
    if data.get("ok").and_then(|v| v.as_bool()) == Some(true) {
        Ok(())
    } else {
        Err(data
            .get("error")
            .and_then(|v| v.as_str())
            .unwrap_or("Unknown error")
            .to_string())
    }
}

pub async fn fetch_schedule_warnings(
    tournament_url: &str,
) -> Result<Vec<crate::types::ScheduleWarning>, String> {
    let c = client();
    let r = with_credentials(c.get(format!(
        "{}/_api/{}/schedule-warnings",
        base(),
        tournament_url
    )))
    .send()
    .await
    .map_err(|e| e.to_string())?;
    let data: crate::types::ScheduleWarningsResponse = response_json(r).await?;
    if data.success {
        Ok(data.warnings)
    } else {
        Err(data
            .error
            .unwrap_or_else(|| "Failed to fetch schedule warnings".to_string()))
    }
}

pub async fn update_match(
    tournament_url: &str,
    match_id: &str,
    req: &UpdateMatchRequest,
) -> Result<(), String> {
    let c = client();
    let r = with_credentials(
        c.put(format!(
            "{}/_api/tournaments/{}/matches/{}",
            base(),
            tournament_url,
            match_id
        ))
        .json(req),
    )
    .send()
    .await
    .map_err(|e| e.to_string())?;

    let data: Value = response_json(r).await?;
    if data.get("success").and_then(|v| v.as_bool()) == Some(true) {
        Ok(())
    } else {
        Err(data
            .get("error")
            .and_then(|v| v.as_str())
            .unwrap_or("Unknown error")
            .to_string())
    }
}

pub async fn force_start_match(
    tournament_url: &str,
    match_id: &str,
    req: &crate::types::ForceStartMatchRequest,
) -> Result<(), String> {
    let c = client();
    let r = with_credentials(
        c.post(format!(
            "{}/_api/tournaments/{}/matches/{}/force-start",
            base(),
            tournament_url,
            match_id
        ))
        .json(req),
    )
    .send()
    .await
    .map_err(|e| e.to_string())?;

    let data: Value = response_json(r).await?;
    if data.get("success").and_then(|v| v.as_bool()) == Some(true) {
        Ok(())
    } else {
        Err(data
            .get("error")
            .and_then(|v| v.as_str())
            .unwrap_or("Unknown error")
            .to_string())
    }
}

/// Save profile text and any locally prepared image changes in one transaction.
pub async fn save_profile_edit(
    kind: &str,
    id: &str,
    profile: &impl serde::Serialize,
    photo: Option<bytes::Bytes>,
    banner: Option<bytes::Bytes>,
    remove_photo: bool,
    remove_banner: bool,
) -> Result<(), String> {
    if !matches!(kind, "players" | "teams") {
        return Err("Unknown profile type".to_string());
    }
    let mut form = reqwest::multipart::Form::new().text(
        "profile",
        serde_json::to_string(profile).map_err(|error| error.to_string())?,
    );
    for (field, image, remove) in [
        ("profile_photo", photo, remove_photo),
        ("banner_photo", banner, remove_banner),
    ] {
        if image.is_some() && remove {
            return Err("Choose either a replacement image or removal, not both.".to_string());
        }
        if let Some(image) = image {
            form = form.part(
                field,
                reqwest::multipart::Part::bytes(image.to_vec()).file_name("image"),
            );
        }
        if remove {
            form = form.text(format!("remove_{field}"), "true");
        }
    }
    let response = with_credentials(
        client()
            .put(format!(
                "{}/_api/{kind}/{}",
                base(),
                urlencoding::encode(id)
            ))
            .multipart(form),
    )
    .send()
    .await
    .map_err(|error| error.to_string())?;
    let data: StatusResponse = response_json(response).await?;
    if data.success {
        Ok(())
    } else {
        Err(data
            .error
            .unwrap_or_else(|| "Your profile could not be saved.".to_string()))
    }
}

async fn upload_event_banner(kind: &str, id: &str, bytes: bytes::Bytes) -> Result<String, String> {
    let response = with_credentials(
        client()
            .post(format!(
                "{}/_api/{}/{}/banner-photo",
                base(),
                kind,
                urlencoding::encode(id)
            ))
            .body(bytes),
    )
    .send()
    .await
    .map_err(|error| error.to_string())?;
    let data: Value = response_json(response).await?;
    if data.get("success").and_then(Value::as_bool) == Some(true) {
        data.get("path")
            .and_then(Value::as_str)
            .map(str::to_string)
            .ok_or_else(|| "No banner path returned".to_string())
    } else {
        Err(data
            .get("error")
            .and_then(Value::as_str)
            .unwrap_or("Banner upload failed")
            .to_string())
    }
}

async fn delete_event_banner(kind: &str, id: &str) -> Result<(), String> {
    let response = with_credentials(client().delete(format!(
        "{}/_api/{}/{}/banner-photo",
        base(),
        kind,
        urlencoding::encode(id)
    )))
    .send()
    .await
    .map_err(|error| error.to_string())?;
    let data: Value = response_json(response).await?;
    if data.get("success").and_then(Value::as_bool) == Some(true) {
        Ok(())
    } else {
        Err(data
            .get("error")
            .and_then(Value::as_str)
            .unwrap_or("Could not remove banner")
            .to_string())
    }
}

pub async fn get_my_player_registration(
    tournament_url: &str,
) -> Result<MyPlayerRegistrationResponse, String> {
    let c = client();
    let r = with_credentials(c.get(format!(
        "{}/_api/tournaments/{}/registrations/player/me",
        base(),
        tournament_url
    )))
    .send()
    .await
    .map_err(|e| e.to_string())?;
    response_json(r).await
}

pub async fn update_my_player_registration(
    tournament_url: &str,
    req: &UpdatePlayerRegistrationRequest,
) -> Result<(), String> {
    let c = client();
    let r = with_credentials(
        c.put(format!(
            "{}/_api/tournaments/{}/registrations/player/me",
            base(),
            tournament_url
        ))
        .json(req),
    )
    .send()
    .await
    .map_err(|e| e.to_string())?;

    let data: Value = response_json(r).await?;
    if data.get("success").and_then(|v| v.as_bool()) == Some(true) {
        Ok(())
    } else {
        Err(data
            .get("error")
            .and_then(|v| v.as_str())
            .unwrap_or("Unknown error")
            .to_string())
    }
}

pub async fn get_my_team_registration(
    tournament_url: &str,
) -> Result<MyTeamRegistrationResponse, String> {
    get_team_registration_for(tournament_url, None).await
}

pub async fn get_team_registration_for(
    tournament_url: &str,
    team_id: Option<&str>,
) -> Result<MyTeamRegistrationResponse, String> {
    let c = client();
    let request = c.get(format!(
        "{}/_api/tournaments/{}/registrations/team/me",
        base(),
        tournament_url
    ));
    let request = if let Some(id) = team_id {
        request.query(&[("team_id", id)])
    } else {
        request
    };
    let r = with_credentials(request)
        .send()
        .await
        .map_err(|e| e.to_string())?;
    response_json(r).await
}

pub async fn update_my_team_registration(
    tournament_url: &str,
    req: &UpdateTeamRegistrationRequest,
) -> Result<(), String> {
    update_team_registration_for(tournament_url, None, req).await
}

pub async fn update_team_registration_for(
    tournament_url: &str,
    team_id: Option<&str>,
    req: &UpdateTeamRegistrationRequest,
) -> Result<(), String> {
    let c = client();
    let request = c
        .put(format!(
            "{}/_api/tournaments/{}/registrations/team/me",
            base(),
            tournament_url
        ))
        .json(req);
    let request = if let Some(id) = team_id {
        request.query(&[("team_id", id)])
    } else {
        request
    };
    let r = with_credentials(request)
        .send()
        .await
        .map_err(|e| e.to_string())?;

    let data: Value = response_json(r).await?;
    if data.get("success").and_then(|v| v.as_bool()) == Some(true) {
        Ok(())
    } else {
        Err(data
            .get("error")
            .and_then(|v| v.as_str())
            .unwrap_or("Unknown error")
            .to_string())
    }
}

pub async fn schedule_setup(tournament_url: &str) -> Result<ScheduleSetupResponse, String> {
    let c = client();
    let r = with_credentials(c.get(format!(
        "{}/_api/tournaments/{}/schedule-setup",
        base(),
        tournament_url
    )))
    .send()
    .await
    .map_err(|e| e.to_string())?;

    if r.status().as_u16() == 403 {
        return Err("Schedule not published".to_string());
    }
    response_json(r).await
}

pub async fn create_match(
    tournament_url: &str,
    req: &CreateMatchRequest,
) -> Result<CreateMatchResponse, String> {
    let c = client();
    let r = with_credentials(
        c.post(format!(
            "{}/_api/tournaments/{}/matches",
            base(),
            tournament_url
        ))
        .json(req),
    )
    .send()
    .await
    .map_err(|e| e.to_string())?;
    response_json(r).await
}

/// Create a break group: one BREAK/STATBREAK/JOIN row per selected field,
/// sharing name / length (and start time for STATBREAK).
pub async fn create_break_group(
    tournament_url: &str,
    req: &CreateBreakGroupRequest,
) -> Result<CreateBreakGroupResponse, String> {
    let c = client();
    let r = with_credentials(
        c.post(format!(
            "{}/_api/tournaments/{}/break-groups",
            base(),
            tournament_url
        ))
        .json(req),
    )
    .send()
    .await
    .map_err(|e| e.to_string())?;
    response_json(r).await
}

pub async fn bulk_match_length(
    tournament_url: &str,
    req: &BulkMatchLengthRequest,
) -> Result<BulkMatchLengthResponse, String> {
    let c = client();
    let r = with_credentials(
        c.post(format!(
            "{}/_api/tournaments/{}/matches/bulk-length",
            base(),
            tournament_url
        ))
        .json(req),
    )
    .send()
    .await
    .map_err(|e| e.to_string())?;

    let data: BulkMatchLengthResponse = response_json(r).await?;
    if data.success {
        Ok(data)
    } else {
        Err(data
            .error
            .unwrap_or_else(|| "Failed to update match lengths".to_string()))
    }
}

/// Edit every same-name break row at once (length / start_time / fields).
pub async fn update_break_group(
    tournament_url: &str,
    name: &str,
    req: &UpdateBreakGroupRequest,
) -> Result<(), String> {
    let c = client();
    let r = with_credentials(
        c.put(format!(
            "{}/_api/tournaments/{}/break-groups/{}",
            base(),
            tournament_url,
            urlencoding::encode(name)
        ))
        .json(req),
    )
    .send()
    .await
    .map_err(|e| e.to_string())?;

    let data: Value = response_json(r).await?;
    if data.get("success").and_then(|v| v.as_bool()) == Some(true) {
        Ok(())
    } else {
        Err(data
            .get("error")
            .and_then(|v| v.as_str())
            .unwrap_or("Unknown error")
            .to_string())
    }
}

/// Delete every same-name break row in the group.
pub async fn delete_break_group(tournament_url: &str, name: &str) -> Result<(), String> {
    let c = client();
    let r = with_credentials(c.delete(format!(
        "{}/_api/tournaments/{}/break-groups/{}",
        base(),
        tournament_url,
        urlencoding::encode(name)
    )))
    .send()
    .await
    .map_err(|e| e.to_string())?;

    let data: Value = response_json(r).await?;
    if data.get("success").and_then(|v| v.as_bool()) == Some(true) {
        Ok(())
    } else {
        Err(data
            .get("error")
            .and_then(|v| v.as_str())
            .unwrap_or("Unknown error")
            .to_string())
    }
}

/// Validate a DSL skip-condition expression. Uses the tournaments blueprint route.
pub async fn validate_dsl(
    tournament_url: &str,
    expression: &str,
) -> Result<ValidateDslResponse, String> {
    let c = client();
    let body = serde_json::json!({ "expression": expression });
    let r = with_credentials(
        c.post(format!("{}/_api/{}/validate-dsl", base(), tournament_url))
            .json(&body),
    )
    .send()
    .await
    .map_err(|e| e.to_string())?;
    response_json(r).await
}

pub async fn delete_match(tournament_url: &str, match_id: &str) -> Result<(), String> {
    let c = client();
    let r = with_credentials(c.delete(format!(
        "{}/_api/tournaments/{}/matches/{}",
        base(),
        tournament_url,
        match_id
    )))
    .send()
    .await
    .map_err(|e| e.to_string())?;

    let data: Value = response_json(r).await?;
    if data.get("success").and_then(|v| v.as_bool()) == Some(true) {
        Ok(())
    } else {
        Err(data
            .get("error")
            .and_then(|v| v.as_str())
            .unwrap_or("Unknown error")
            .to_string())
    }
}

pub async fn create_field(
    tournament_url: &str,
    req: &CreateFieldRequest,
) -> Result<CreateFieldResponse, String> {
    let c = client();
    let r = with_credentials(
        c.post(format!(
            "{}/_api/tournaments/{}/fields",
            base(),
            tournament_url
        ))
        .json(req),
    )
    .send()
    .await
    .map_err(|e| e.to_string())?;
    response_json(r).await
}

pub async fn delete_field(tournament_url: &str, field_id: u32) -> Result<(), String> {
    let c = client();
    let r = with_credentials(c.delete(format!(
        "{}/_api/tournaments/{}/fields/{}",
        base(),
        tournament_url,
        field_id
    )))
    .send()
    .await
    .map_err(|e| e.to_string())?;

    let data: Value = response_json(r).await?;
    if data.get("success").and_then(|v| v.as_bool()) == Some(true) {
        Ok(())
    } else {
        Err(data
            .get("error")
            .and_then(|v| v.as_str())
            .unwrap_or("Unknown error")
            .to_string())
    }
}

pub async fn list_event_footage(
    tournament_url: &str,
) -> Result<crate::types::FootageListResponse, String> {
    let c = client();
    let r = with_credentials(c.get(format!(
        "{}/_api/tournaments/{}/footage",
        base(),
        tournament_url
    )))
    .send()
    .await
    .map_err(|e| e.to_string())?;
    response_json(r).await
}

pub async fn retry_match_footage_upload(
    tournament_url: &str,
    match_id: &str,
    camera_uuid: &str,
) -> Result<(), String> {
    let c = client();
    let r = with_credentials(c.post(format!(
        "{}/_api/tournaments/{}/matches/{}/footage/{}/retry",
        base(),
        tournament_url,
        match_id,
        camera_uuid
    )))
    .send()
    .await
    .map_err(|e| e.to_string())?;

    let data: Value = response_json(r).await?;
    if data.get("success").and_then(|v| v.as_bool()) == Some(true) {
        Ok(())
    } else {
        Err(data
            .get("error")
            .and_then(|v| v.as_str())
            .unwrap_or("Unknown error")
            .to_string())
    }
}

pub async fn delete_match_footage(
    tournament_url: &str,
    match_id: &str,
    camera_uuid: &str,
) -> Result<(), String> {
    let c = client();
    let r = with_credentials(c.delete(format!(
        "{}/_api/tournaments/{}/matches/{}/footage/{}",
        base(),
        tournament_url,
        match_id,
        camera_uuid
    )))
    .send()
    .await
    .map_err(|e| e.to_string())?;

    let data: Value = response_json(r).await?;
    if data.get("success").and_then(|v| v.as_bool()) == Some(true) {
        Ok(())
    } else {
        Err(data
            .get("error")
            .and_then(|v| v.as_str())
            .unwrap_or("Unknown error")
            .to_string())
    }
}

pub async fn create_tag(
    tournament_url: &str,
    req: &CreateTagRequest,
) -> Result<CreateTagResponse, String> {
    let c = client();
    let r = with_credentials(
        c.post(format!(
            "{}/_api/tournaments/{}/tags",
            base(),
            tournament_url
        ))
        .json(req),
    )
    .send()
    .await
    .map_err(|e| e.to_string())?;
    response_json(r).await
}

pub async fn delete_tag(tournament_url: &str, tag_id: u32) -> Result<(), String> {
    let c = client();
    let resp = with_credentials(c.delete(format!(
        "{}/_api/tournaments/{}/tags/{}",
        base(),
        tournament_url,
        tag_id
    )))
    .send()
    .await
    .map_err(|e| e.to_string())?;

    if resp.status().is_success() {
        let data: Value = resp.json().await.map_err(|e| e.to_string())?;
        if data.get("success").and_then(|v| v.as_bool()) == Some(true) {
            return Ok(());
        }
        return Err(data
            .get("error")
            .and_then(|v| v.as_str())
            .unwrap_or("Unknown error")
            .to_string());
    }
    let text = resp.text().await.unwrap_or_default();
    let err_msg = serde_json::from_str::<Value>(&text)
        .ok()
        .and_then(|v| v.get("error").cloned())
        .and_then(|v| v.as_str().map(String::from))
        .unwrap_or_else(|| format!("Delete failed: {}", truncate_error_body(&text, 200)));
    Err(err_msg)
}

pub async fn create_script_variable(
    tournament_url: &str,
    req: &CreateScriptVariableRequest,
) -> Result<CreateScriptVariableResponse, String> {
    let c = client();
    let r = with_credentials(
        c.post(format!(
            "{}/_api/tournaments/{}/script-variables",
            base(),
            tournament_url
        ))
        .json(req),
    )
    .send()
    .await
    .map_err(|e| e.to_string())?;
    response_json(r).await
}

pub async fn update_script_variable(
    tournament_url: &str,
    var_id: u32,
    req: &UpdateScriptVariableRequest,
) -> Result<(), String> {
    let c = client();
    let r = with_credentials(
        c.put(format!(
            "{}/_api/tournaments/{}/script-variables/{}",
            base(),
            tournament_url,
            var_id
        ))
        .json(req),
    )
    .send()
    .await
    .map_err(|e| e.to_string())?;

    let data: Value = response_json(r).await?;
    if data.get("success").and_then(|v| v.as_bool()) == Some(true) {
        Ok(())
    } else {
        Err(data
            .get("error")
            .and_then(|v| v.as_str())
            .unwrap_or("Unknown error")
            .to_string())
    }
}

pub async fn delete_script_variable(tournament_url: &str, var_id: u32) -> Result<(), String> {
    let c = client();
    let r = with_credentials(c.delete(format!(
        "{}/_api/tournaments/{}/script-variables/{}",
        base(),
        tournament_url,
        var_id
    )))
    .send()
    .await
    .map_err(|e| e.to_string())?;

    let data: Value = response_json(r).await?;
    if data.get("success").and_then(|v| v.as_bool()) == Some(true) {
        Ok(())
    } else {
        Err(data
            .get("error")
            .and_then(|v| v.as_str())
            .unwrap_or("Unknown error")
            .to_string())
    }
}

#[allow(dead_code)]
pub async fn update_all_references(tournament_url: &str) -> Result<(), String> {
    let c = client();
    let r = with_credentials(c.post(format!(
        "{}/_api/tournaments/{}/update-all-references",
        base(),
        tournament_url
    )))
    .send()
    .await
    .map_err(|e| e.to_string())?;

    let data: Value = response_json(r).await?;
    if data.get("success").and_then(|v| v.as_bool()) == Some(true) {
        Ok(())
    } else {
        Err(data
            .get("error")
            .and_then(|v| v.as_str())
            .unwrap_or("Unknown error")
            .to_string())
    }
}

#[allow(dead_code)]
pub async fn push_back_matches(tournament_url: &str, req: &PushBackRequest) -> Result<(), String> {
    let c = client();
    let r = with_credentials(
        c.post(format!(
            "{}/_api/tournaments/{}/push-back-matches",
            base(),
            tournament_url
        ))
        .json(req),
    )
    .send()
    .await
    .map_err(|e| e.to_string())?;

    let data: Value = response_json(r).await?;
    if data.get("success").and_then(|v| v.as_bool()) == Some(true) {
        Ok(())
    } else {
        Err(data
            .get("error")
            .and_then(|v| v.as_str())
            .unwrap_or("Unknown error")
            .to_string())
    }
}

pub async fn update_tags(tournament_url: &str, req: &UpdateTagsRequest) -> Result<(), String> {
    let c = client();
    let r = with_credentials(
        c.post(format!(
            "{}/_api/tournaments/{}/update-tags",
            base(),
            tournament_url
        ))
        .json(req),
    )
    .send()
    .await
    .map_err(|e| e.to_string())?;

    let data: Value = response_json(r).await?;
    if data.get("success").and_then(|v| v.as_bool()) == Some(true) {
        Ok(())
    } else {
        Err(data
            .get("error")
            .and_then(|v| v.as_str())
            .unwrap_or("Unknown error")
            .to_string())
    }
}

pub async fn export_schedule(tournament_url: &str) -> Result<ExportScheduleResponse, String> {
    let c = client();
    let r = with_credentials(c.get(format!(
        "{}/_api/tournaments/{}/export-schedule",
        base(),
        tournament_url
    )))
    .send()
    .await
    .map_err(|e| e.to_string())?;
    response_json(r).await
}

pub async fn import_schedule(
    tournament_url: &str,
    req: &ImportScheduleRequest,
) -> Result<ImportScheduleResponse, String> {
    let c = client();
    let r = with_credentials(
        c.post(format!(
            "{}/_api/tournaments/{}/import-schedule",
            base(),
            tournament_url
        ))
        .json(req),
    )
    .send()
    .await
    .map_err(|e| e.to_string())?;

    let data: Value = response_json(r).await?;
    if data.get("success").and_then(|v| v.as_bool()) == Some(true) {
        let warnings = data
            .get("warnings")
            .and_then(|v| serde_json::from_value(v.clone()).ok())
            .unwrap_or_default();
        Ok(ImportScheduleResponse { warnings })
    } else {
        Err(data
            .get("error")
            .and_then(|v| v.as_str())
            .unwrap_or("Unknown error")
            .to_string())
    }
}

#[derive(serde::Deserialize)]
pub struct GetPenaltyTypesResponse {
    pub penalty_types: Vec<PenaltyType>,
}

#[derive(serde::Deserialize)]
pub struct CreatePenaltyTypeResponse {
    pub success: bool,
    pub penalty_type: PenaltyType,
}

pub async fn get_penalty_types(tournament_url: &str) -> Result<GetPenaltyTypesResponse, String> {
    let c = client();
    let r = c
        .get(format!("{}/_api/{}/penalty-types", base(), tournament_url))
        .send()
        .await
        .map_err(|e| e.to_string())?;
    response_json(r).await
}

/// Reconcile an unconfirmed creation before offering another POST. Never retry
/// a write automatically: the original response may have been lost after commit.
pub async fn check_penalty_creation(
    scope_url: &str,
    league: bool,
    known_ids: &[i32],
    name: &str,
    color: &str,
    desc: &str,
) -> Result<bool, String> {
    let scope = if league {
        format!("leagues/{}", scope_url)
    } else {
        scope_url.to_string()
    };
    let response =
        with_credentials(client().get(format!("{}/_api/{}/penalty-types", base(), scope)))
            .header("Cache-Control", "no-cache")
            .send()
            .await
            .map_err(|e| e.to_string())?;
    let data: GetPenaltyTypesResponse = response_json(response).await?;
    Ok(data.penalty_types.iter().any(|penalty| {
        !known_ids.contains(&penalty.id)
            && penalty.name == name
            && penalty.color.eq_ignore_ascii_case(color)
            && penalty.desc.as_deref().unwrap_or("") == desc
    }))
}

pub async fn create_penalty_type(
    tournament_url: &str,
    name: &str,
    color: Option<&str>,
    desc: Option<&str>,
) -> Result<CreatePenaltyTypeResponse, String> {
    let c = client();
    let body = serde_json::json!({
        "name": name,
        "color": color,
        "desc": desc
    });
    let r = with_credentials(
        c.post(format!("{}/_api/{}/penalty-types", base(), tournament_url))
            .json(&body),
    )
    .send()
    .await
    .map_err(|e| e.to_string())?;
    response_json(r).await
}

pub async fn update_penalty_type(
    tournament_url: &str,
    pt_id: i32,
    name: Option<&str>,
    color: Option<&str>,
    desc: Option<&str>,
) -> Result<Value, String> {
    let c = client();
    let mut body = serde_json::Map::new();
    if let Some(n) = name {
        body.insert("name".to_string(), serde_json::json!(n));
    }
    if let Some(c_val) = color {
        body.insert("color".to_string(), serde_json::json!(c_val));
    }
    if let Some(d) = desc {
        body.insert("desc".to_string(), serde_json::json!(d));
    }

    let r = with_credentials(
        c.patch(format!(
            "{}/_api/{}/penalty-types/{}",
            base(),
            tournament_url,
            pt_id
        ))
        .json(&body),
    )
    .send()
    .await
    .map_err(|e| e.to_string())?;
    response_json(r).await
}

pub async fn delete_penalty_type(tournament_url: &str, pt_id: i32) -> Result<Value, String> {
    let c = client();
    let r = with_credentials(c.delete(format!(
        "{}/_api/{}/penalty-types/{}",
        base(),
        tournament_url,
        pt_id
    )))
    .send()
    .await
    .map_err(|e| e.to_string())?;
    response_json(r).await
}

pub async fn get_player_penalty_history(
    tournament_url: &str,
    player_id: &str,
    match_id: &str,
    point_id: &str,
) -> Result<crate::types::PlayerPenaltyHistoryResponse, String> {
    let c = client();
    let url = format!(
        "{}/_api/{}/players/{}/penalty-history?match_id={}&point_id={}",
        base(),
        tournament_url,
        player_id,
        match_id,
        urlencoding::encode(point_id),
    );
    let r = with_credentials(c.get(&url))
        .send()
        .await
        .map_err(|e| e.to_string())?;
    response_json(r).await
}

pub async fn delete_point_note(tournament_url: &str, note_id: &str) -> Result<Value, String> {
    let c = client();
    let body = serde_json::json!({ "note_id": note_id });
    let r = with_credentials(
        c.post(format!(
            "{}/_api/{}/delete-point-note",
            base(),
            tournament_url
        ))
        .json(&body),
    )
    .send()
    .await
    .map_err(|e| e.to_string())?;
    response_json(r).await
}

pub async fn sidecomps_list(tournament_url: &str) -> Result<Vec<SideCompSummary>, String> {
    let c = client();
    let r = with_credentials(c.get(format!("{}/_api/{}/sidecomps", base(), tournament_url)))
        .send()
        .await
        .map_err(|e| e.to_string())?;
    response_json(r).await
}

pub async fn sidecomp_detail(comp_id: i32) -> Result<SideCompDetail, String> {
    let c = client();
    let r = with_credentials(c.get(format!("{}/_api/sidecomps/{}", base(), comp_id)))
        .send()
        .await
        .map_err(|e| e.to_string())?;
    response_json(r).await
}

pub async fn sidecomp_create(
    tournament_url: &str,
    name: &str,
    type_: &str,
    description: Option<&str>,
    allowed_weapons: Option<&[String]>,
    only_show_top_n_results: Option<i32>,
) -> Result<Value, String> {
    let c = client();
    let mut body = serde_json::Map::new();
    body.insert("name".to_string(), serde_json::json!(name));
    body.insert("type".to_string(), serde_json::json!(type_));
    body.insert(
        "description".to_string(),
        serde_json::json!(description.unwrap_or("")),
    );
    if let Some(weapons) = allowed_weapons {
        body.insert("allowed_weapons".to_string(), serde_json::json!(weapons));
    }
    body.insert(
        "only_show_top_n_results".to_string(),
        serde_json::json!(only_show_top_n_results),
    );
    let r = with_credentials(
        c.post(format!("{}/_api/{}/sidecomps", base(), tournament_url))
            .json(&body),
    )
    .send()
    .await
    .map_err(|e| e.to_string())?;
    response_json(r).await
}

pub async fn sidecomp_update(
    comp_id: i32,
    name: Option<&str>,
    type_: Option<&str>,
    description: Option<&str>,
    registration_open: Option<bool>,
    active: Option<bool>,
    track_losses: Option<bool>,
    track_chain_losses: Option<bool>,
    track_break_losses: Option<bool>,
    track_matchups: Option<bool>,
    allowed_weapons: Option<&[String]>,
    only_show_top_n_results: Option<i32>,
) -> Result<Value, String> {
    let c = client();
    let mut body = serde_json::Map::new();
    if let Some(n) = name {
        body.insert("name".to_string(), serde_json::json!(n));
    }
    if let Some(t) = type_ {
        body.insert("type".to_string(), serde_json::json!(t));
    }
    if let Some(d) = description {
        body.insert("description".to_string(), serde_json::json!(d));
    }
    if let Some(open) = registration_open {
        body.insert("registration_open".to_string(), serde_json::json!(open));
    }
    if let Some(is_active) = active {
        body.insert("active".to_string(), serde_json::json!(is_active));
    }
    if let Some(track) = track_losses {
        body.insert("track_losses".to_string(), serde_json::json!(track));
    }
    if let Some(track) = track_chain_losses {
        body.insert("track_chain_losses".to_string(), serde_json::json!(track));
    }
    if let Some(track) = track_break_losses {
        body.insert("track_break_losses".to_string(), serde_json::json!(track));
    }
    if let Some(track) = track_matchups {
        body.insert("track_matchups".to_string(), serde_json::json!(track));
    }
    if let Some(weapons) = allowed_weapons {
        body.insert("allowed_weapons".to_string(), serde_json::json!(weapons));
    }
    body.insert(
        "only_show_top_n_results".to_string(),
        serde_json::json!(only_show_top_n_results),
    );
    let r = with_credentials(
        c.patch(format!("{}/_api/sidecomps/{}", base(), comp_id))
            .json(&body),
    )
    .send()
    .await
    .map_err(|e| e.to_string())?;
    response_json(r).await
}

pub async fn sidecomp_delete(comp_id: i32) -> Result<Value, String> {
    let c = client();
    let r = with_credentials(c.delete(format!("{}/_api/sidecomps/{}", base(), comp_id)))
        .send()
        .await
        .map_err(|e| e.to_string())?;
    response_json(r).await
}

pub async fn sidecomp_register(comp_id: i32, weapon: &str) -> Result<Value, String> {
    let c = client();
    let body = serde_json::json!({"weapon": weapon});
    let r = with_credentials(
        c.post(format!("{}/_api/sidecomps/{}/register", base(), comp_id))
            .json(&body),
    )
    .send()
    .await
    .map_err(|e| e.to_string())?;
    response_json(r).await
}

pub async fn sidecomp_update_registration(comp_id: i32, weapon: &str) -> Result<Value, String> {
    let c = client();
    let body = serde_json::json!({"weapon": weapon});
    let r = with_credentials(
        c.patch(format!(
            "{}/_api/sidecomps/{}/registration",
            base(),
            comp_id
        ))
        .json(&body),
    )
    .send()
    .await
    .map_err(|e| e.to_string())?;
    response_json(r).await
}

pub async fn sidecomp_deregister(comp_id: i32) -> Result<Value, String> {
    let c = client();
    let r = with_credentials(c.post(format!("{}/_api/sidecomps/{}/deregister", base(), comp_id)))
        .send()
        .await
        .map_err(|e| e.to_string())?;
    response_json(r).await
}

pub async fn sidecomp_to_register_player_as_to(
    comp_id: i32,
    player_id: &str,
    weapon: &str,
) -> Result<SideCompRegisterPlayerResponse, String> {
    let c = client();
    let body = serde_json::json!({"player_id": player_id, "weapon": weapon});
    let r = with_credentials(
        c.post(format!(
            "{}/_api/sidecomps/{}/register-player-as-to",
            base(),
            comp_id
        ))
        .json(&body),
    )
    .send()
    .await
    .map_err(|e| e.to_string())?;
    response_json(r).await
}

pub async fn sidecomp_to_update_player_as_to(
    comp_id: i32,
    player_id: &str,
    weapon: &str,
) -> Result<SideCompRegisterPlayerResponse, String> {
    let c = client();
    let body = serde_json::json!({"player_id": player_id, "weapon": weapon});
    let r = with_credentials(
        c.post(format!(
            "{}/_api/sidecomps/{}/update-player-as-to",
            base(),
            comp_id
        ))
        .json(&body),
    )
    .send()
    .await
    .map_err(|e| e.to_string())?;
    response_json(r).await
}

pub async fn sidecomp_to_deregister_player_as_to(
    comp_id: i32,
    player_id: &str,
) -> Result<Value, String> {
    let c = client();
    let body = serde_json::json!({"player_id": player_id});
    let r = with_credentials(
        c.post(format!(
            "{}/_api/sidecomps/{}/deregister-player-as-to",
            base(),
            comp_id
        ))
        .json(&body),
    )
    .send()
    .await
    .map_err(|e| e.to_string())?;
    response_json(r).await
}

pub async fn sidecomp_eligible_players(comp_id: i32) -> Result<EligiblePlayersResponse, String> {
    let c = client();
    let r = with_credentials(c.get(format!(
        "{}/_api/sidecomps/{}/eligible-players",
        base(),
        comp_id
    )))
    .send()
    .await
    .map_err(|e| e.to_string())?;
    response_json(r).await
}

pub async fn sidecomp_enter_results_roster(
    comp_id: i32,
    entry_number_query: Option<&str>,
) -> Result<SideCompEnterRoster, String> {
    let mut url = format!("{}/_api/sidecomps/{}/enter-results-roster", base(), comp_id);
    if let Some(query) = entry_number_query
        .map(str::trim)
        .filter(|query| !query.is_empty())
    {
        url.push_str("?q=");
        url.push_str(&urlencoding::encode(query));
    }
    let c = client();
    let r = with_credentials(c.get(url))
        .send()
        .await
        .map_err(|e| e.to_string())?;
    response_json(r).await
}

pub async fn sidecomp_log_result(
    comp_id: i32,
    registration_id: Option<i32>,
    player_id: &str,
    points: i32,
) -> Result<SideCompResultEntry, String> {
    let c = client();
    let body = serde_json::json!({
        "registration_id": registration_id,
        "player_id": player_id,
        "points": points,
    });
    let r = with_credentials(
        c.post(format!("{}/_api/sidecomps/{}/results", base(), comp_id))
            .json(&body),
    )
    .send()
    .await
    .map_err(|e| e.to_string())?;
    response_json(r).await
}

pub async fn sidecomp_log_matchup(
    comp_id: i32,
    winner_registration_id: Option<i32>,
    winner_player_id: Option<&str>,
    loser_registration_id: Option<i32>,
    loser_player_id: Option<&str>,
) -> Result<Vec<SideCompResultEntry>, String> {
    let c = client();
    let body = serde_json::json!({
        "winner_registration_id": winner_registration_id,
        "winner_player_id": winner_player_id,
        "loser_registration_id": loser_registration_id,
        "loser_player_id": loser_player_id,
    });
    let r = with_credentials(
        c.post(format!("{}/_api/sidecomps/{}/matchups", base(), comp_id))
            .json(&body),
    )
    .send()
    .await
    .map_err(|e| e.to_string())?;
    let payload: MatchupLogResponse = response_json(r).await?;
    Ok(payload.results)
}

#[derive(serde::Deserialize)]
struct MatchupLogResponse {
    results: Vec<SideCompResultEntry>,
}

pub async fn sidecomp_flag_result(
    result_uuid: &str,
    flagged: bool,
) -> Result<SideCompResultEntry, String> {
    let c = client();
    let body = serde_json::json!({ "flagged": flagged });
    let r = with_credentials(
        c.patch(format!("{}/_api/sidecomps/results/{}", base(), result_uuid))
            .json(&body),
    )
    .send()
    .await
    .map_err(|e| e.to_string())?;
    response_json(r).await
}

pub async fn sidecomp_delete_result(result_uuid: &str) -> Result<Value, String> {
    let c = client();
    let r =
        with_credentials(c.delete(format!("{}/_api/sidecomps/results/{}", base(), result_uuid)))
            .send()
            .await
            .map_err(|e| e.to_string())?;
    response_json(r).await
}

pub async fn sidecomp_set_result_valid(
    result_uuid: &str,
    valid: bool,
) -> Result<SideCompResultEntry, String> {
    let c = client();
    let body = serde_json::json!({ "valid": valid });
    let r = with_credentials(
        c.patch(format!("{}/_api/sidecomps/results/{}", base(), result_uuid))
            .json(&body),
    )
    .send()
    .await
    .map_err(|e| e.to_string())?;
    response_json(r).await
}

pub async fn sidecomp_manage_results(comp_id: i32) -> Result<SideCompManageResults, String> {
    let c = client();
    let r = with_credentials(c.get(format!(
        "{}/_api/sidecomps/{}/manage-results",
        base(),
        comp_id
    )))
    .send()
    .await
    .map_err(|e| e.to_string())?;
    response_json(r).await
}

pub async fn sidecomp_finalize(comp_id: i32) -> Result<Value, String> {
    let c = client();
    let r = with_credentials(c.post(format!("{}/_api/sidecomps/{}/finalize", base(), comp_id)))
        .send()
        .await
        .map_err(|e| e.to_string())?;
    response_json(r).await
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum StandingsError {
    NoAccess,
    Request(String),
}

impl std::fmt::Display for StandingsError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::NoAccess => write!(
                f,
                "These standings are unavailable or you no longer have access."
            ),
            Self::Request(message) => write!(f, "{message}"),
        }
    }
}

pub async fn sidecomp_standings(
    comp_id: i32,
    table: Option<&str>,
    weapon: Option<&str>,
    sort: Option<&str>,
) -> Result<SideCompStandings, StandingsError> {
    let mut selection = Vec::new();
    if let Some(table) = table {
        selection.push(("table", table));
    }
    if let Some(weapon) = weapon {
        selection.push(("weapon", weapon));
    }
    if let Some(sort) = sort {
        selection.push(("sort", sort));
    }
    let c = client();
    let r = with_credentials(
        c.get(format!("{}/_api/sidecomps/{}/standings", base(), comp_id))
            .query(&selection),
    )
    .send()
    .await
    .map_err(|error| StandingsError::Request(error.to_string()))?;
    if matches!(r.status().as_u16(), 401 | 403 | 404) {
        return Err(StandingsError::NoAccess);
    }
    response_json(r).await.map_err(StandingsError::Request)
}

#[derive(serde::Deserialize)]
struct RedirectResponse {
    redirect: String,
}

#[derive(serde::Deserialize)]
struct OAuthClientsResponse {
    clients: Vec<OAuthClient>,
}

#[derive(serde::Deserialize)]
pub struct OAuthClientResponse {
    pub client: OAuthClient,
    pub client_secret: Option<String>,
}

#[derive(serde::Deserialize)]
struct ClientSecretResponse {
    client_secret: String,
}

#[derive(serde::Deserialize)]
struct ConnectedAppsResponse {
    apps: Vec<ConnectedApp>,
}

/// `query` is the authorization request's query string, without the leading `?`.
pub async fn oauth_authorization_request(query: &str) -> Result<OAuthAuthorizationRequest, String> {
    let r = with_credentials(client().get(format!("{}/_api/oauth/authorize?{}", base(), query)))
        .send()
        .await
        .map_err(|e| e.to_string())?;
    response_json(r).await
}

/// Returns the URL to send the browser to.
pub async fn oauth_decide(query: &str, approve: bool) -> Result<String, String> {
    let body = serde_json::json!({ "approve": approve });
    let r = with_credentials(
        client()
            .post(format!("{}/_api/oauth/authorize?{}", base(), query))
            .json(&body),
    )
    .send()
    .await
    .map_err(|e| e.to_string())?;
    response_json::<RedirectResponse>(r)
        .await
        .map(|response| response.redirect)
}

pub async fn oauth_clients() -> Result<Vec<OAuthClient>, String> {
    let r = with_credentials(client().get(format!("{}/_api/oauth/clients", base())))
        .send()
        .await
        .map_err(|e| e.to_string())?;
    response_json::<OAuthClientsResponse>(r)
        .await
        .map(|response| response.clients)
}

pub async fn create_oauth_client(
    name: &str,
    homepage_url: &str,
    redirect_uris: &[String],
    confidential: bool,
) -> Result<OAuthClientResponse, String> {
    let body = serde_json::json!({
        "name": name,
        "homepage_url": homepage_url,
        "redirect_uris": redirect_uris,
        "confidential": confidential,
    });
    let r = with_credentials(
        client()
            .post(format!("{}/_api/oauth/clients", base()))
            .json(&body),
    )
    .send()
    .await
    .map_err(|e| e.to_string())?;
    response_json(r).await
}

pub async fn update_oauth_client(
    client_id: &str,
    name: &str,
    homepage_url: &str,
    redirect_uris: &[String],
) -> Result<OAuthClient, String> {
    let body = serde_json::json!({
        "name": name,
        "homepage_url": homepage_url,
        "redirect_uris": redirect_uris,
    });
    let r = with_credentials(
        client()
            .put(format!("{}/_api/oauth/clients/{}", base(), client_id))
            .json(&body),
    )
    .send()
    .await
    .map_err(|e| e.to_string())?;
    response_json::<OAuthClientResponse>(r)
        .await
        .map(|response| response.client)
}

pub async fn rotate_oauth_client_secret(client_id: &str) -> Result<String, String> {
    let r = with_credentials(client().post(format!(
        "{}/_api/oauth/clients/{}/secret",
        base(),
        client_id
    )))
    .send()
    .await
    .map_err(|e| e.to_string())?;
    response_json::<ClientSecretResponse>(r)
        .await
        .map(|response| response.client_secret)
}

pub async fn delete_oauth_client(client_id: &str) -> Result<(), String> {
    let r =
        with_credentials(client().delete(format!("{}/_api/oauth/clients/{}", base(), client_id)))
            .send()
            .await
            .map_err(|e| e.to_string())?;
    response_json::<Value>(r).await.map(|_| ())
}

pub async fn connected_apps() -> Result<Vec<ConnectedApp>, String> {
    let r = with_credentials(client().get(format!("{}/_api/oauth/connected-apps", base())))
        .send()
        .await
        .map_err(|e| e.to_string())?;
    response_json::<ConnectedAppsResponse>(r)
        .await
        .map(|response| response.apps)
}

pub async fn disconnect_app(client_id: &str) -> Result<(), String> {
    let r = with_credentials(client().delete(format!(
        "{}/_api/oauth/connected-apps/{}",
        base(),
        client_id
    )))
    .send()
    .await
    .map_err(|e| e.to_string())?;
    response_json::<Value>(r).await.map(|_| ())
}

// Historical tournaments

pub async fn create_historical_tournament(
    name: &str,
    url_slug: &str,
    location: &str,
    start_date: &str,
    end_date: &str,
    teams: &[(String, String)],
) -> Result<CreateTournamentResponse, String> {
    let teams_json: Vec<_> = teams
        .iter()
        .map(|(team_name, shortname)| serde_json::json!({ "name": team_name, "shortname": shortname }))
        .collect();
    let body = serde_json::json!({
        "name": name,
        "url": url_slug,
        "location": location,
        "start_date": start_date,
        "end_date": end_date,
        "teams": teams_json,
    });
    let r = with_credentials(
        client()
            .post(format!("{}/_api/create-historical-tournament", base()))
            .json(&body),
    )
    .send()
    .await
    .map_err(|e| e.to_string())?;
    response_json(r).await
}

fn historical_records_url(tournament_url: &str, path: &str) -> String {
    format!(
        "{}/_api/tournaments/{}/records{}",
        base(),
        tournament_url,
        path
    )
}

pub async fn historical_records(tournament_url: &str) -> Result<HistoricalRecordsResponse, String> {
    let r = with_credentials(client().get(historical_records_url(tournament_url, "")))
        .send()
        .await
        .map_err(|e| e.to_string())?;
    response_json(r).await
}

pub async fn historical_update_details(
    tournament_url: &str,
    name: &str,
    location: &str,
    start_date: &str,
    end_date: &str,
    about: &str,
    published: bool,
) -> Result<HistoricalRecordsResponse, String> {
    let body = serde_json::json!({
        "name": name,
        "location": location,
        "start_date": start_date,
        "end_date": end_date,
        "about": about,
        "published": published,
    });
    let r = with_credentials(
        client()
            .put(historical_records_url(tournament_url, "/details"))
            .json(&body),
    )
    .send()
    .await
    .map_err(|e| e.to_string())?;
    response_json(r).await
}

pub async fn historical_add_teams(
    tournament_url: &str,
    teams: impl serde::Serialize,
) -> Result<HistoricalRecordsResponse, String> {
    let body = serde_json::json!({ "teams": teams });
    let r = with_credentials(
        client()
            .post(historical_records_url(tournament_url, "/teams"))
            .json(&body),
    )
    .send()
    .await
    .map_err(|e| e.to_string())?;
    response_json(r).await
}

pub async fn historical_rename_team(
    tournament_url: &str,
    team_id: &str,
    name: &str,
    shortname: &str,
) -> Result<HistoricalRecordsResponse, String> {
    let body = serde_json::json!({ "name": name, "shortname": shortname });
    let url = historical_records_url(tournament_url, &format!("/teams/{}", team_id));
    let r = with_credentials(client().put(url).json(&body))
        .send()
        .await
        .map_err(|e| e.to_string())?;
    response_json(r).await
}

pub async fn historical_remove_team(
    tournament_url: &str,
    team_id: &str,
) -> Result<HistoricalRecordsResponse, String> {
    let url = historical_records_url(tournament_url, &format!("/teams/{}", team_id));
    let r = with_credentials(client().delete(url))
        .send()
        .await
        .map_err(|e| e.to_string())?;
    response_json(r).await
}

pub async fn historical_invite_team_to_claim(
    tournament_url: &str,
    placeholder_team_id: &str,
    invited_team_id: &str,
) -> Result<HistoricalRecordsResponse, String> {
    let body = serde_json::json!({ "team_id": invited_team_id });
    let url = historical_records_url(
        tournament_url,
        &format!("/teams/{}/claim-invitation", placeholder_team_id),
    );
    let r = with_credentials(client().put(url).json(&body))
        .send()
        .await
        .map_err(|e| e.to_string())?;
    response_json(r).await
}

pub async fn historical_cancel_claim_invitation(
    tournament_url: &str,
    placeholder_team_id: &str,
) -> Result<HistoricalRecordsResponse, String> {
    let url = historical_records_url(
        tournament_url,
        &format!("/teams/{}/claim-invitation", placeholder_team_id),
    );
    let r = with_credentials(client().delete(url))
        .send()
        .await
        .map_err(|e| e.to_string())?;
    response_json(r).await
}

/// Creates the match when `match_uuid` is `None`, otherwise replaces it.
pub async fn historical_save_match(
    tournament_url: &str,
    match_uuid: Option<&str>,
    input: &HistoricalMatchInput,
) -> Result<HistoricalRecordsResponse, String> {
    let request = match match_uuid {
        Some(uuid) => client().put(historical_records_url(
            tournament_url,
            &format!("/matches/{}", uuid),
        )),
        None => client().post(historical_records_url(tournament_url, "/matches")),
    };
    let r = with_credentials(request.json(input))
        .send()
        .await
        .map_err(|e| e.to_string())?;
    response_json(r).await
}

pub async fn historical_delete_match(
    tournament_url: &str,
    match_uuid: &str,
) -> Result<HistoricalRecordsResponse, String> {
    let url = historical_records_url(tournament_url, &format!("/matches/{}", match_uuid));
    let r = with_credentials(client().delete(url))
        .send()
        .await
        .map_err(|e| e.to_string())?;
    response_json(r).await
}

fn historical_roster_url(tournament_url: &str, team_id: &str, path: &str) -> String {
    format!(
        "{}/_api/tournaments/{}/rosters/{}{}",
        base(),
        tournament_url,
        team_id,
        path
    )
}

pub async fn historical_roster(
    tournament_url: &str,
    team_id: &str,
) -> Result<HistoricalRosterResponse, String> {
    let r = with_credentials(client().get(historical_roster_url(tournament_url, team_id, "")))
        .send()
        .await
        .map_err(|e| e.to_string())?;
    response_json(r).await
}

pub async fn historical_invite_player(
    tournament_url: &str,
    team_id: &str,
    player_id: &str,
    jersey_name: &str,
    jersey_number: &str,
) -> Result<HistoricalRosterResponse, String> {
    let body = serde_json::json!({
        "player_id": player_id,
        "jersey_name": jersey_name,
        "jersey_number": jersey_number,
    });
    let url = historical_roster_url(tournament_url, team_id, "/players");
    let r = with_credentials(client().post(url).json(&body))
        .send()
        .await
        .map_err(|e| e.to_string())?;
    response_json(r).await
}

pub async fn historical_remove_player(
    tournament_url: &str,
    team_id: &str,
    player_id: &str,
) -> Result<HistoricalRosterResponse, String> {
    let url = historical_roster_url(tournament_url, team_id, &format!("/players/{}", player_id));
    let r = with_credentials(client().delete(url))
        .send()
        .await
        .map_err(|e| e.to_string())?;
    response_json(r).await
}

/// Open claim invitations (for a team) or roster invitations (for a player),
/// optionally only those for one tournament.
pub async fn my_invitations(tournament_url: Option<&str>) -> Result<MyInvitationsResponse, String> {
    let mut request = client().get(format!("{}/_api/me/invitations", base()));
    if let Some(url) = tournament_url {
        request = request.query(&[("tournament", url)]);
    }
    let r = with_credentials(request)
        .send()
        .await
        .map_err(|e| e.to_string())?;
    response_json(r).await
}

/// Invitations and pending requests for a team the signed-in account manages.
pub async fn managed_team_invitations(
    tournament_url: Option<&str>,
    team_id: &str,
) -> Result<MyInvitationsResponse, String> {
    let mut request = client()
        .get(format!("{}/_api/me/invitations", base()))
        .query(&[("team_id", team_id)]);
    if let Some(url) = tournament_url {
        request = request.query(&[("tournament", url)]);
    }
    let r = with_credentials(request)
        .send()
        .await
        .map_err(|e| e.to_string())?;
    response_json(r).await
}

pub async fn respond_to_claim_invitation(invitation_id: u32, accept: bool) -> Result<(), String> {
    let action = if accept { "accept" } else { "decline" };
    let url = format!(
        "{}/_api/me/invitations/claims/{}/{}",
        base(),
        invitation_id,
        action
    );
    let r = with_credentials(client().post(url))
        .send()
        .await
        .map_err(|e| e.to_string())?;
    response_json::<Value>(r).await.map(|_| ())
}

pub async fn historical_unclaim_team(
    tournament_url: &str,
    team_id: &str,
) -> Result<HistoricalRecordsResponse, String> {
    let url = historical_records_url(tournament_url, &format!("/teams/{}/unclaim", team_id));
    let r = with_credentials(client().post(url))
        .send()
        .await
        .map_err(|e| e.to_string())?;
    response_json(r).await
}

pub async fn historical_decide_claim_request(
    tournament_url: &str,
    request_id: u32,
    approve: bool,
) -> Result<HistoricalRecordsResponse, String> {
    let action = if approve { "approve" } else { "decline" };
    let url = format!(
        "{}/_api/tournaments/{}/claim-requests/{}/{}",
        base(),
        tournament_url,
        request_id,
        action
    );
    let r = with_credentials(client().post(url))
        .send()
        .await
        .map_err(|e| e.to_string())?;
    response_json(r).await
}

pub async fn historical_request_claim(
    tournament_url: &str,
    team_id: &str,
    placeholder_team_id: &str,
) -> Result<(), String> {
    let body =
        serde_json::json!({ "team_id": team_id, "placeholder_team_id": placeholder_team_id });
    let url = format!(
        "{}/_api/tournaments/{}/claim-requests",
        base(),
        tournament_url
    );
    let r = with_credentials(client().post(url).json(&body))
        .send()
        .await
        .map_err(|e| e.to_string())?;
    response_json::<Value>(r).await.map(|_| ())
}

pub async fn historical_withdraw_claim_request(
    tournament_url: &str,
    team_id: &str,
) -> Result<(), String> {
    let url = format!(
        "{}/_api/tournaments/{}/claim-requests/mine",
        base(),
        tournament_url
    );
    let r = with_credentials(client().delete(url).query(&[("team_id", team_id)]))
        .send()
        .await
        .map_err(|e| e.to_string())?;
    response_json::<Value>(r).await.map(|_| ())
}

pub async fn historical_request_roster(
    tournament_url: &str,
    team_id: &str,
    jersey_name: &str,
    jersey_number: &str,
) -> Result<(), String> {
    let body = serde_json::json!({
        "team_id": team_id,
        "jersey_name": jersey_name,
        "jersey_number": jersey_number,
    });
    let url = format!(
        "{}/_api/tournaments/{}/roster-requests",
        base(),
        tournament_url
    );
    let r = with_credentials(client().post(url).json(&body))
        .send()
        .await
        .map_err(|e| e.to_string())?;
    response_json::<Value>(r).await.map(|_| ())
}

pub async fn historical_withdraw_roster_request(tournament_url: &str) -> Result<(), String> {
    let url = format!(
        "{}/_api/tournaments/{}/roster-requests/mine",
        base(),
        tournament_url
    );
    let r = with_credentials(client().delete(url))
        .send()
        .await
        .map_err(|e| e.to_string())?;
    response_json::<Value>(r).await.map(|_| ())
}

pub async fn historical_decide_roster_request(
    tournament_url: &str,
    team_id: &str,
    registration_id: u32,
    approve: bool,
) -> Result<HistoricalRosterResponse, String> {
    let action = if approve { "approve" } else { "decline" };
    let url = historical_roster_url(
        tournament_url,
        team_id,
        &format!("/requests/{}/{}", registration_id, action),
    );
    let r = with_credentials(client().post(url))
        .send()
        .await
        .map_err(|e| e.to_string())?;
    response_json(r).await
}

pub async fn respond_to_roster_invitation(
    registration_id: u32,
    accept: bool,
) -> Result<(), String> {
    let action = if accept { "accept" } else { "decline" };
    let url = format!(
        "{}/_api/me/invitations/rosters/{}/{}",
        base(),
        registration_id,
        action
    );
    let r = with_credentials(client().post(url))
        .send()
        .await
        .map_err(|e| e.to_string())?;
    response_json::<Value>(r).await.map(|_| ())
}

pub async fn upload_tournament_banner_photo(
    id: &str,
    bytes: bytes::Bytes,
) -> Result<String, String> {
    upload_event_banner("tournaments", id, bytes).await
}

pub async fn delete_tournament_banner_photo(id: &str) -> Result<(), String> {
    delete_event_banner("tournaments", id).await
}

pub async fn upload_league_banner_photo(id: &str, bytes: bytes::Bytes) -> Result<String, String> {
    upload_event_banner("leagues", id, bytes).await
}

pub async fn delete_league_banner_photo(id: &str) -> Result<(), String> {
    delete_event_banner("leagues", id).await
}

pub async fn schedule_item(tournament_url: &str, id: i32) -> Result<ScheduleItemData, String> {
    let r = with_credentials(client().get(format!(
        "{}/_api/tournaments/{tournament_url}/schedule-items/{id}",
        base()
    )))
    .send()
    .await
    .map_err(|e| e.to_string())?;
    response_json(r).await
}

pub async fn save_schedule_item(
    tournament_url: &str,
    id: Option<i32>,
    body: &SaveScheduleItem,
) -> Result<ScheduleItemData, String> {
    let url = format!(
        "{}/_api/tournaments/{tournament_url}/schedule-items",
        base()
    );
    let request = if let Some(id) = id {
        client().put(format!("{url}/{id}"))
    } else {
        client().post(url)
    };
    let r = with_credentials(request.json(body))
        .send()
        .await
        .map_err(|e| e.to_string())?;
    response_json(r).await
}

pub async fn delete_schedule_item(tournament_url: &str, id: i32) -> Result<Value, String> {
    let r = with_credentials(client().delete(format!(
        "{}/_api/tournaments/{tournament_url}/schedule-items/{id}",
        base()
    )))
    .send()
    .await
    .map_err(|e| e.to_string())?;
    response_json(r).await
}

pub async fn create_scheduled_sidecomp(
    tournament_url: &str,
    name: &str,
    kind: &str,
    description: &str,
    schedule: &SaveScheduleItem,
) -> Result<Value, String> {
    let body = serde_json::json!({ "name": name, "type": kind, "description": description, "schedule": schedule });
    let r = with_credentials(
        client()
            .post(format!("{}/_api/{tournament_url}/sidecomps", base()))
            .json(&body),
    )
    .send()
    .await
    .map_err(|e| e.to_string())?;
    response_json(r).await
}

/// Team-management requests always include the selected team in the path.
pub async fn team_management_get<T: serde::de::DeserializeOwned>(path: &str) -> Result<T, String> {
    let response = with_credentials(client().get(format!("{}/_api/teams/{}", base(), path)))
        .send()
        .await
        .map_err(|error| error.to_string())?;
    response_json(response).await
}

pub async fn paid_entries(team_id: Option<&str>) -> Result<crate::types::PaidEntriesResponse, String> {
    let mut request = client().get(format!("{}/_api/paid-entries", base()));
    if let Some(team_id) = team_id {
        request = request.query(&[("team_id", team_id)]);
    }
    let response = with_credentials(request).send().await.map_err(|error| error.to_string())?;
    response_json(response).await
}

/// `action` is `transfer`, `revoke`, or `decline`.
pub async fn paid_entry_action(entry_id: u32, action: &str, body: &serde_json::Value) -> Result<StatusResponse, String> {
    let url = format!("{}/_api/paid-entries/{}/{}", base(), entry_id, action);
    let response = with_credentials(client().post(url).json(body)).send().await.map_err(|error| error.to_string())?;
    response_json(response).await
}

pub async fn payout_account() -> Result<crate::types::PayoutAccountResponse, String> {
    let response = with_credentials(client().get(format!("{}/_api/payments/payout-account", base())))
        .send().await.map_err(|error| error.to_string())?;
    response_json(response).await
}

#[derive(serde::Deserialize)]
struct UrlResponse {
    url: String,
}

#[derive(serde::Deserialize)]
struct PayoutAccountRefresh {
    account: crate::types::PayoutAccount,
}

/// A link to Stripe's hosted onboarding for the signed-in player.
pub async fn payout_onboarding_url() -> Result<String, String> {
    let url = format!("{}/_api/payments/payout-account/onboarding", base());
    let response = with_credentials(client().post(url)).send().await.map_err(|error| error.to_string())?;
    response_json::<UrlResponse>(response).await.map(|link| link.url)
}

pub async fn refresh_payout_account() -> Result<crate::types::PayoutAccount, String> {
    let url = format!("{}/_api/payments/payout-account/refresh", base());
    let response = with_credentials(client().post(url)).send().await.map_err(|error| error.to_string())?;
    response_json::<PayoutAccountRefresh>(response).await.map(|refreshed| refreshed.account)
}

/// `scope_kind` is `events` or `leagues`.
pub async fn online_payment_settings(scope_kind: &str, slug: &str) -> Result<crate::types::OnlinePaymentSettings, String> {
    let url = format!("{}/_api/payments/settings/{}/{}", base(), scope_kind, urlencoding::encode(slug));
    let response = with_credentials(client().get(url)).send().await.map_err(|error| error.to_string())?;
    response_json(response).await
}

pub async fn update_online_payment_settings(
    scope_kind: &str,
    slug: &str,
    enabled: bool,
    payout_account_id: Option<u32>,
) -> Result<crate::types::OnlinePaymentSettings, String> {
    let url = format!("{}/_api/payments/settings/{}/{}", base(), scope_kind, urlencoding::encode(slug));
    let body = serde_json::json!({"enabled": enabled, "payout_account_id": payout_account_id});
    let response = with_credentials(client().put(url).json(&body)).send().await.map_err(|error| error.to_string())?;
    response_json(response).await
}

/// `registrant` is `team` or `player`; `team_id` picks a managed team.
pub async fn checkout_options(
    scope_kind: &str,
    slug: &str,
    registrant: &str,
    team_id: Option<&str>,
) -> Result<crate::types::CheckoutOptions, String> {
    let mut url = format!(
        "{}/_api/payments/checkout/{}/{}?registrant={}",
        base(),
        scope_kind,
        urlencoding::encode(slug),
        registrant
    );
    if let Some(team_id) = team_id {
        url.push_str(&format!("&team_id={}", urlencoding::encode(team_id)));
    }
    let response = with_credentials(client().get(url)).send().await.map_err(|error| error.to_string())?;
    response_json(response).await
}

/// Starts a Stripe checkout and returns its URL. `form` holds the
/// registration fields, which are ignored when paying for an existing
/// registration.
pub async fn start_checkout(
    scope_kind: &str,
    slug: &str,
    registrant: &str,
    team_id: Option<&str>,
    form: serde_json::Value,
    return_path: &str,
) -> Result<String, String> {
    let url = format!("{}/_api/payments/checkout/{}/{}", base(), scope_kind, urlencoding::encode(slug));
    let body = serde_json::json!({
        "registrant": registrant,
        "team_id": team_id,
        "form": form,
        "return_path": return_path,
    });
    let response = with_credentials(client().post(url).json(&body)).send().await.map_err(|error| error.to_string())?;
    response_json::<UrlResponse>(response).await.map(|checkout| checkout.url)
}

pub async fn sync_checkout(session_id: &str) -> Result<crate::types::CheckoutStatus, String> {
    let url = format!("{}/_api/payments/checkouts/{}/sync", base(), urlencoding::encode(session_id));
    let response = with_credentials(client().post(url)).send().await.map_err(|error| error.to_string())?;
    response_json(response).await
}

pub async fn team_management_write(
    path: &str,
    method: &str,
    body: &serde_json::Value,
) -> Result<StatusResponse, String> {
    let method =
        reqwest::Method::from_bytes(method.as_bytes()).map_err(|error| error.to_string())?;
    let response = with_credentials(
        client()
            .request(method, format!("{}/_api/teams/{}", base(), path))
            .json(body),
    )
    .send()
    .await
    .map_err(|error| error.to_string())?;
    response_json(response).await
}
