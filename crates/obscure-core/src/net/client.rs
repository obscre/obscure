// SPDX-License-Identifier: GPL-3.0-only
// Copyright (C) 2026 Obscure contributors
//
// Adapted from OneLauncher, packages/oneclient_net/src/service.rs
// Copyright (C) 2023~CURRENT  Polyfrost and Contributors
// See ATTRIBUTION.md.

use std::sync::Arc;
use std::time::Duration;

use reqwest::header::{ACCEPT, AUTHORIZATION, CONTENT_TYPE, HeaderMap, LOCATION, RETRY_AFTER};
use reqwest::{ClientBuilder, Method, Response, Url, redirect};
use tokio::sync::{OwnedSemaphorePermit, Semaphore};

use super::Profile;
use crate::{Error, Result};

/// The same for everyone: app name and version only.
const USER_AGENT: &str = concat!("Obscure/", env!("CARGO_PKG_VERSION"));

pub(super) const MAX_PARALLEL: usize = 8;
const MAX_REDIRECTS: usize = 5;
pub(crate) const MAX_RETRY_AFTER: Duration = Duration::from_secs(60);

/// Create one and clone it. Clones share their connections and download limit.
#[derive(Clone)]
pub struct Client {
    http: reqwest::Client,
    slots: Arc<Semaphore>,
    /// Lets tests use a local server without HTTPS. Hosts are still checked.
    #[cfg(test)]
    plain_http: bool,
}

impl Client {
    pub fn new() -> Result<Self> {
        Self::build(reqwest::Client::builder().https_only(true))
    }

    fn build(builder: ClientBuilder) -> Result<Self> {
        let http = builder
            .user_agent(USER_AGENT)
            // `get` follows redirects itself, so that it can check each one.
            .redirect(redirect::Policy::none())
            .connect_timeout(Duration::from_secs(10))
            .read_timeout(Duration::from_secs(30))
            .build()?;
        Ok(Self {
            http,
            slots: Arc::new(Semaphore::new(MAX_PARALLEL)),
            #[cfg(test)]
            plain_http: false,
        })
    }

    /// Every request goes through here, and so does every redirect.
    fn check(&self, profile: Profile, url: &Url) -> Result<()> {
        #[cfg(test)]
        if self.plain_http {
            return profile.check_host(url);
        }
        profile.check(url)
    }

    /// Returns only successful responses. Error bodies are never read.
    pub(super) async fn get(&self, profile: Profile, url: &str) -> Result<Response> {
        self.send(profile, Method::GET, url, None).await
    }

    /// Follows redirects for GET only. A POST is never sent anywhere else.
    async fn send(
        &self,
        profile: Profile,
        method: Method,
        url: &str,
        json: Option<Vec<u8>>,
    ) -> Result<Response> {
        let mut url = Url::parse(url).map_err(|_| Error::InvalidUrl)?;
        for _ in 0..=MAX_REDIRECTS {
            self.check(profile, &url)?;
            let mut request = self.http.request(method.clone(), url.clone());
            if let Some(json) = &json {
                request = request
                    .header(CONTENT_TYPE, "application/json")
                    .body(json.clone());
            }
            let response = request.send().await?;
            let status = response.status();
            if status.is_success() {
                return Ok(response);
            }
            if !status.is_redirection() || method != Method::GET {
                return Err(Error::HttpStatus {
                    status: status.as_u16(),
                    retry_after: retry_after(response.headers()),
                });
            }
            let location = response.headers().get(LOCATION);
            url = location
                .and_then(|location| location.to_str().ok())
                .and_then(|location| url.join(location).ok())
                .ok_or(Error::InvalidUrl)?;
        }
        Err(Error::TooManyRedirects)
    }

    /// For the few lists that have no published hash. Their only protection is
    /// HTTPS, so everything else must be a [`Download`](super::Download).
    pub(crate) async fn fetch_unverified(
        &self,
        profile: Profile,
        url: &str,
        limit: usize,
    ) -> Result<Vec<u8>> {
        let response = self.get(profile, url).await?;
        read_limited(response, limit).await
    }

    /// An API request with a JSON body or none. Returns the body, which may not
    /// be larger than `limit`, and the response headers.
    pub(crate) async fn api(
        &self,
        profile: Profile,
        url: &str,
        json: Option<Vec<u8>>,
        limit: usize,
    ) -> Result<(Vec<u8>, HeaderMap)> {
        let method = match json {
            Some(_) => Method::POST,
            None => Method::GET,
        };
        let response = self.send(profile, method, url, json).await?;
        let headers = response.headers().clone();
        Ok((read_limited(response, limit).await?, headers))
    }

    /// One request that is never redirected, for sign-in. Unlike [`api`](Self::api)
    /// it returns error answers too, because their bodies say what went wrong.
    /// A redirect is an error. The body may not be larger than `limit`.
    pub(crate) async fn exchange(
        &self,
        profile: Profile,
        request: Exchange<'_>,
    ) -> Result<(u16, Vec<u8>)> {
        let url = Url::parse(request.url).map_err(|_| Error::InvalidUrl)?;
        self.check(profile, &url)?;
        let mut builder = self
            .http
            .request(request.method, url)
            .header(ACCEPT, "application/json");
        for (name, value) in request.headers {
            builder = builder.header(*name, *value);
        }
        if let Some(token) = request.bearer {
            builder = builder.header(AUTHORIZATION, format!("Bearer {token}"));
        }
        if let Some((content_type, body)) = request.body {
            builder = builder.header(CONTENT_TYPE, content_type).body(body);
        }
        let response = builder.send().await?;
        let status = response.status();
        if status.is_redirection() {
            return Err(Error::HttpStatus {
                status: status.as_u16(),
                retry_after: None,
            });
        }
        Ok((
            status.as_u16(),
            read_limited(response, request.limit).await?,
        ))
    }

    /// Waits until fewer than [`MAX_PARALLEL`] downloads are running.
    pub(super) async fn slot(&self) -> OwnedSemaphorePermit {
        let slot = self.slots.clone().acquire_owned().await;
        slot.expect("the semaphore is never closed")
    }
}

/// A request for [`Client::exchange`].
pub(crate) struct Exchange<'a> {
    pub method: Method,
    pub url: &'a str,
    /// The content type and the body.
    pub body: Option<(&'static str, Vec<u8>)>,
    /// Sent as `Authorization: Bearer`.
    pub bearer: Option<&'a str>,
    pub headers: &'a [(&'static str, &'static str)],
    pub limit: usize,
}

async fn read_limited(mut response: Response, limit: usize) -> Result<Vec<u8>> {
    let mut data = Vec::new();
    while let Some(chunk) = response.chunk().await? {
        if data.len() + chunk.len() > limit {
            return Err(Error::TooLarge {
                limit: limit as u64,
            });
        }
        data.extend_from_slice(&chunk);
    }
    Ok(data)
}

/// `Retry-After`, or Modrinth's `X-Ratelimit-Reset` if that is missing.
pub(crate) fn retry_after(headers: &HeaderMap) -> Option<Duration> {
    let header = headers
        .get(RETRY_AFTER)
        .or_else(|| headers.get("x-ratelimit-reset"))?;
    let wait = Duration::from_secs(header.to_str().ok()?.trim().parse().ok()?);
    Some(wait.min(MAX_RETRY_AFTER))
}

#[cfg(test)]
impl Client {
    /// Sends requests for `hosts` to this computer, over plain HTTP.
    pub(crate) fn for_tests(hosts: &[&str]) -> Self {
        let local = std::net::SocketAddr::from(([127, 0, 0, 1], 0));
        let mut builder = reqwest::Client::builder().no_proxy();
        for host in hosts {
            builder = builder.resolve(host, local);
        }
        let mut client = Self::build(builder).unwrap();
        client.plain_http = true;
        client
    }
}
