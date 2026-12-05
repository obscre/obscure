// SPDX-License-Identifier: GPL-3.0-only
// Copyright (C) 2026 Obscure contributors
//
// Adapted from OneLauncher, packages/oneclient_auth/src/msa.rs and error.rs
// Copyright (C) 2023~CURRENT  Polyfrost and Contributors
// See ATTRIBUTION.md. The browser flow, offline accounts, username logging,
// logging of full answers, and Sentry were left out.

//! The requests of a sign-in: Microsoft's device code, Xbox Live, XSTS, and
//! Minecraft services. Answers are read only for what is needed, and no error
//! carries a token or an answer's text.

use std::time::Duration;

use reqwest::{Method, Url};
use serde::Deserialize;
use serde_json::{Value, json};

use super::{CLIENT_ID, DeviceCode, Endpoints, SCOPES, Secret, XboxProblem};
use crate::clock::Clock;
use crate::net::{Client, Exchange, Profile};
use crate::{Error, Result};

/// No real answer comes close.
pub(super) const MAX_ANSWER: usize = 256 << 10;
/// RFC 8628 says 5 seconds when the server gives none.
const DEFAULT_INTERVAL: u64 = 5;
const MAX_INTERVAL: u64 = 60;
/// RFC 8628 section 3.5: wait 5 seconds longer after `slow_down`.
const SLOW_DOWN: Duration = Duration::from_secs(5);
/// Microsoft gives 15 minutes.
const MAX_LIFETIME: u64 = 30 * 60;
const MAX_USER_CODE: usize = 16;

/// The only hosts a verification address may name. It is shown to the
/// player, never requested, so a link shortener such as `aka.ms` is refused.
const VERIFICATION_HOSTS: &[&str] = &[
    "microsoft.com",
    "www.microsoft.com",
    "login.microsoftonline.com",
    "login.live.com",
];

const FORM: &str = "application/x-www-form-urlencoded";
const JSON: &str = "application/json";
const XBOX_HEADERS: &[(&str, &str)] = &[("x-xbl-contract-version", "1")];

/// What every request needs.
pub(super) struct Net<'a> {
    pub client: &'a Client,
    pub clock: &'a dyn Clock,
    pub endpoints: &'a Endpoints,
}

/// The Microsoft tokens. Only the refresh token is ever saved.
pub(super) struct MicrosoftTokens {
    pub access: Secret,
    pub refresh: Secret,
}

/// What a finished chain gives.
pub(super) struct MinecraftSession {
    pub uuid: String,
    pub name: String,
    pub token: Secret,
    /// Milliseconds since 1970, from the clock.
    pub expires_at: u64,
}

impl Net<'_> {
    async fn send(
        &self,
        method: Method,
        url: &str,
        body: Option<(&'static str, Vec<u8>)>,
        bearer: Option<&Secret>,
        headers: &[(&'static str, &'static str)],
    ) -> Result<(u16, Vec<u8>)> {
        let request = Exchange {
            method,
            url,
            body,
            bearer: bearer.map(Secret::expose),
            headers,
            limit: MAX_ANSWER,
        };
        self.client.exchange(Profile::SignIn, request).await
    }

    async fn form(&self, url: &str, pairs: &[(&str, &str)]) -> Result<(u16, Vec<u8>)> {
        let body = form_body(pairs).into_bytes();
        self.send(Method::POST, url, Some((FORM, body)), None, &[])
            .await
    }

    async fn json(
        &self,
        url: &str,
        body: &Value,
        headers: &[(&'static str, &'static str)],
    ) -> Result<(u16, Vec<u8>)> {
        let body = serde_json::to_vec(body)?;
        self.send(Method::POST, url, Some((JSON, body)), None, headers)
            .await
    }

    async fn get(&self, url: &str, token: &Secret) -> Result<(u16, Vec<u8>)> {
        self.send(Method::GET, url, None, Some(token), &[]).await
    }
}

/// `application/x-www-form-urlencoded`, encoded the way `Url` encodes queries.
fn form_body(pairs: &[(&str, &str)]) -> String {
    let mut url = Url::parse("http://form/").expect("a valid address");
    url.query_pairs_mut().extend_pairs(pairs);
    url.query().unwrap_or_default().to_owned()
}

/// Parses an answer, without ever quoting it: a parse error can contain parts
/// of the text.
fn parse<T: for<'de> Deserialize<'de>>(step: &'static str, body: &[u8]) -> Result<T> {
    serde_json::from_slice(body).map_err(|_| Error::SignInAnswer(step))
}

/// A token as it may travel in a header or a form: printable ASCII only.
fn token(step: &'static str, value: String) -> Result<Secret> {
    let printable = |c: char| c.is_ascii_graphic();
    match !value.is_empty() && value.len() <= MAX_ANSWER && value.chars().all(printable) {
        true => Ok(Secret(value)),
        false => Err(Error::SignInAnswer(step)),
    }
}

#[derive(Deserialize)]
struct OAuthError {
    error: String,
}

/// The `error` of an OAuth error answer, if it is one.
fn oauth_error(body: &[u8]) -> Option<String> {
    serde_json::from_slice::<OAuthError>(body)
        .ok()
        .map(|answer| answer.error)
}

/// Errors that mean the app registration is wrong, not the player's account.
fn is_registration_error(error: &str) -> bool {
    matches!(error, "invalid_client" | "unauthorized_client")
}

/// Step 1: asks Microsoft for a code the player enters on another device.
pub(super) async fn device_code(net: &Net<'_>) -> Result<DeviceCode> {
    const STEP: &str = "Microsoft device code";

    #[derive(Deserialize)]
    struct Answer {
        device_code: String,
        user_code: String,
        verification_uri: String,
        expires_in: u64,
        #[serde(default)]
        interval: Option<u64>,
    }

    let url = format!("{}/devicecode", net.endpoints.microsoft);
    let (status, body) = net
        .form(&url, &[("client_id", CLIENT_ID), ("scope", SCOPES)])
        .await?;
    if status != 200 {
        return Err(match oauth_error(&body) {
            Some(error) if is_registration_error(&error) => Error::AppRegistration,
            _ => Error::SignInFailed { step: STEP, status },
        });
    }
    let answer: Answer = parse(STEP, &body)?;
    let user_code = answer.user_code;
    let valid_code = |c: char| c.is_ascii_uppercase() || c.is_ascii_digit() || c == '-';
    if user_code.is_empty() || user_code.len() > MAX_USER_CODE || !user_code.chars().all(valid_code)
    {
        return Err(Error::SignInAnswer(STEP));
    }
    if answer.expires_in == 0 {
        return Err(Error::SignInAnswer(STEP));
    }
    let interval = answer
        .interval
        .unwrap_or(DEFAULT_INTERVAL)
        .clamp(DEFAULT_INTERVAL, MAX_INTERVAL);
    Ok(DeviceCode {
        user_code,
        verification_uri: check_verification_uri(&answer.verification_uri)?,
        expires_in: Duration::from_secs(answer.expires_in.min(MAX_LIFETIME)),
        interval: Duration::from_secs(interval),
        device_code: token(STEP, answer.device_code)?,
        started: net.clock.now(),
    })
}

/// Plain HTTPS on one of [`VERIFICATION_HOSTS`]: no user name, password, or
/// port, so the address shown is the address opened.
pub(super) fn check_verification_uri(address: &str) -> Result<String> {
    let url = Url::parse(address).map_err(|_| Error::UnsafeSignInAddress)?;
    let host = url.host_str().unwrap_or_default();
    let plain = url.scheme() == "https"
        && url.username().is_empty()
        && url.password().is_none()
        && url.port().is_none()
        && VERIFICATION_HOSTS.contains(&host);
    match plain {
        true => Ok(url.to_string()),
        false => Err(Error::UnsafeSignInAddress),
    }
}

/// Step 2: waits for the player, asking every interval, until the code expires.
pub(super) async fn wait_for_player(net: &Net<'_>, code: &DeviceCode) -> Result<MicrosoftTokens> {
    const STEP: &str = "Microsoft sign-in";
    let deadline = code.started + code.expires_in;
    let url = format!("{}/token", net.endpoints.microsoft);
    let mut interval = code.interval;
    loop {
        if net.clock.now() + interval > deadline {
            return Err(Error::SignInExpired);
        }
        net.clock.sleep(interval).await;
        let pairs = [
            ("grant_type", "urn:ietf:params:oauth:grant-type:device_code"),
            ("client_id", CLIENT_ID),
            ("device_code", code.device_code.expose()),
        ];
        let (status, body) = match net.form(&url, &pairs).await {
            Ok(answer) => answer,
            // A dropped connection: ask again at the next interval.
            Err(Error::Http(_)) => continue,
            Err(error) => return Err(error),
        };
        if status == 200 {
            return microsoft_tokens(STEP, &body, None);
        }
        match oauth_error(&body).as_deref() {
            Some("authorization_pending") => {}
            Some("slow_down") => {
                interval = (interval + SLOW_DOWN).min(Duration::from_secs(MAX_INTERVAL))
            }
            Some("authorization_declined") => return Err(Error::SignInDeclined),
            Some("expired_token" | "bad_verification_code") => return Err(Error::SignInExpired),
            Some(error) if is_registration_error(error) => return Err(Error::AppRegistration),
            _ => return Err(Error::SignInFailed { step: STEP, status }),
        }
    }
}

/// Gets new tokens with a saved refresh token. Microsoft replaces the refresh
/// token, so the caller must save the new one.
pub(super) async fn refresh(net: &Net<'_>, refresh: &Secret) -> Result<MicrosoftTokens> {
    const STEP: &str = "Microsoft refresh";
    let url = format!("{}/token", net.endpoints.microsoft);
    let pairs = [
        ("client_id", CLIENT_ID),
        ("grant_type", "refresh_token"),
        ("refresh_token", refresh.expose()),
        ("scope", SCOPES),
    ];
    let (status, body) = net.form(&url, &pairs).await?;
    if status == 200 {
        return microsoft_tokens(STEP, &body, Some(refresh));
    }
    Err(match oauth_error(&body).as_deref() {
        // Expired, revoked, or the password changed. Only a new sign-in helps.
        Some("invalid_grant" | "interaction_required" | "consent_required") => Error::SignInAgain,
        Some(error) if is_registration_error(error) => Error::AppRegistration,
        _ => Error::SignInFailed { step: STEP, status },
    })
}

fn microsoft_tokens(
    step: &'static str,
    body: &[u8],
    old_refresh: Option<&Secret>,
) -> Result<MicrosoftTokens> {
    #[derive(Deserialize)]
    struct Answer {
        access_token: String,
        refresh_token: Option<String>,
    }
    let answer: Answer = parse(step, body)?;
    let refresh = match (answer.refresh_token, old_refresh) {
        (Some(refresh), _) => token(step, refresh)?,
        // Microsoft always sends one with `offline_access`, but the old one
        // stays valid if it does not.
        (None, Some(old)) => old.clone(),
        (None, None) => return Err(Error::SignInAnswer(step)),
    };
    Ok(MicrosoftTokens {
        access: token(step, answer.access_token)?,
        refresh,
    })
}

/// Steps 3 to 7: from a Microsoft access token to a Minecraft token, checking
/// that the account owns the game and has a profile.
pub(super) async fn minecraft(net: &Net<'_>, microsoft: &Secret) -> Result<MinecraftSession> {
    let user = xbox(
        net,
        "Xbox Live",
        &format!("{}/user/authenticate", net.endpoints.xbox),
        &json!({
            "Properties": {
                "AuthMethod": "RPS",
                "SiteName": "user.auth.xboxlive.com",
                "RpsTicket": format!("d={}", microsoft.expose()),
            },
            "RelyingParty": "http://auth.xboxlive.com",
            "TokenType": "JWT",
        }),
    )
    .await?;
    let xsts = xbox(
        net,
        "XSTS",
        &format!("{}/xsts/authorize", net.endpoints.xsts),
        &json!({
            "Properties": {
                "SandboxId": "RETAIL",
                "UserTokens": [user.token.expose()],
            },
            "RelyingParty": "rp://api.minecraftservices.com/",
            "TokenType": "JWT",
        }),
    )
    .await?;

    let (token, lifetime) = login_with_xbox(net, &xsts).await?;
    let expires_at = net.clock.unix_millis() + lifetime.as_millis() as u64;
    let owned = owns_game(net, &token).await?;
    match (profile(net, &token).await?, owned) {
        // Game Pass accounts can have a profile without the store's entitlement.
        (Some((uuid, name)), _) => Ok(MinecraftSession {
            uuid,
            name,
            token,
            expires_at,
        }),
        (None, true) => Err(Error::NoProfile),
        (None, false) => Err(Error::NotOwned),
    }
}

struct XboxToken {
    token: Secret,
    user_hash: String,
}

async fn xbox(net: &Net<'_>, step: &'static str, url: &str, body: &Value) -> Result<XboxToken> {
    #[derive(Deserialize)]
    #[serde(rename_all = "PascalCase")]
    struct Answer {
        token: String,
        display_claims: Claims,
    }
    #[derive(Deserialize)]
    struct Claims {
        xui: Vec<UserClaim>,
    }
    #[derive(Deserialize)]
    struct UserClaim {
        uhs: String,
    }
    #[derive(Deserialize)]
    struct Refusal {
        #[serde(rename = "XErr")]
        code: Value,
    }

    let (status, body) = net.json(url, body, XBOX_HEADERS).await?;
    if status != 200 {
        let refusal = serde_json::from_slice::<Refusal>(&body).ok();
        let code = refusal.and_then(|refusal| match refusal.code {
            Value::Number(code) => code.as_u64(),
            Value::String(code) => code.parse().ok(),
            _ => None,
        });
        return Err(match code {
            Some(code) => Error::Xbox(XboxProblem::from_code(code)),
            None => Error::SignInFailed { step, status },
        });
    }
    let answer: Answer = parse(step, &body)?;
    let user_hash = answer
        .display_claims
        .xui
        .into_iter()
        .next()
        .map(|claim| claim.uhs)
        .filter(|hash| {
            !hash.is_empty() && hash.len() <= 64 && hash.chars().all(|c| c.is_ascii_alphanumeric())
        })
        .ok_or(Error::SignInAnswer(step))?;
    Ok(XboxToken {
        token: token(step, answer.token)?,
        user_hash,
    })
}

async fn login_with_xbox(net: &Net<'_>, xsts: &XboxToken) -> Result<(Secret, Duration)> {
    const STEP: &str = "Minecraft login";

    #[derive(Deserialize)]
    struct Answer {
        access_token: String,
        expires_in: u64,
    }

    let url = format!("{}/authentication/login_with_xbox", net.endpoints.minecraft);
    let identity = format!("XBL3.0 x={};{}", xsts.user_hash, xsts.token.expose());
    let (status, body) = net
        .json(&url, &json!({ "identityToken": identity }), &[])
        .await?;
    match status {
        200 => {}
        // Apps need Mojang's approval to use Minecraft services.
        403 => return Err(Error::AppNotApproved),
        status => return Err(Error::SignInFailed { step: STEP, status }),
    }
    let answer: Answer = parse(STEP, &body)?;
    if answer.expires_in == 0 {
        return Err(Error::SignInAnswer(STEP));
    }
    let lifetime = Duration::from_secs(answer.expires_in.min(7 * 24 * 60 * 60));
    Ok((token(STEP, answer.access_token)?, lifetime))
}

/// Whether the store lists Minecraft: Java Edition for the account.
async fn owns_game(net: &Net<'_>, token: &Secret) -> Result<bool> {
    const STEP: &str = "game ownership";

    #[derive(Deserialize)]
    struct Answer {
        #[serde(default)]
        items: Vec<Item>,
    }
    #[derive(Deserialize)]
    struct Item {
        name: String,
    }

    let url = format!("{}/entitlements/mcstore", net.endpoints.minecraft);
    let (status, body) = net.get(&url, token).await?;
    if status != 200 {
        return Err(Error::SignInFailed { step: STEP, status });
    }
    let answer: Answer = parse(STEP, &body)?;
    let owned = answer
        .items
        .iter()
        .any(|item| matches!(item.name.as_str(), "product_minecraft" | "game_minecraft"));
    Ok(owned)
}

/// The profile's UUID, without dashes, and name. `None` if there is none.
async fn profile(net: &Net<'_>, token: &Secret) -> Result<Option<(String, String)>> {
    const STEP: &str = "Minecraft profile";

    #[derive(Deserialize)]
    struct Answer {
        id: String,
        name: String,
    }

    let url = format!("{}/minecraft/profile", net.endpoints.minecraft);
    let (status, body) = net.get(&url, token).await?;
    match status {
        200 => {}
        404 => return Ok(None),
        status => return Err(Error::SignInFailed { step: STEP, status }),
    }
    let answer: Answer = parse(STEP, &body)?;
    let uuid = answer.id.to_ascii_lowercase();
    let valid_uuid = uuid.len() == 32 && uuid.chars().all(|c| c.is_ascii_hexdigit());
    let name = answer.name;
    let valid_name = (1..=16).contains(&name.len())
        && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_');
    match valid_uuid && valid_name {
        true => Ok(Some((uuid, name))),
        false => Err(Error::SignInAnswer(STEP)),
    }
}
