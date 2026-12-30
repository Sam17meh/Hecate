use super::{
    GitHubClient, MAX_GITHUB_ERROR_RESPONSE_BYTES, limits, read_response_limited,
    select_github_token,
};
use reqwest::{
    Url,
    blocking::Response,
    header::{ACCEPT, AUTHORIZATION, HeaderValue, LOCATION, USER_AGENT},
};
use std::fmt;
use std::time::{Duration, Instant};

pub(super) const API: &str = "https://api.github.com";
pub(super) const ARCHIVES: &str = "https://codeload.github.com";
pub(super) const TIMEOUT: Duration = Duration::from_secs(30);

pub(super) enum Authentication {
    Anonymous,
    Bearer(HeaderValue),
}

impl Authentication {
    pub(super) fn environment() -> Result<Self, Error> {
        let read = |key| match std::env::var(key) {
            Ok(value) => Ok(Some(value)),
            Err(std::env::VarError::NotPresent) => Ok(None),
            Err(_) => Err(Error::InvalidCredential),
        };
        let primary = read("GITHUB_TOKEN")?;
        let fallback = if primary.as_ref().is_none_or(|s| s.trim().is_empty()) {
            read("GH_TOKEN")?
        } else {
            None
        };
        Self::resolve(primary, fallback)
    }

    pub(super) fn resolve(
        primary: Option<String>,
        fallback: Option<String>,
    ) -> Result<Self, Error> {
        let Some(token) = select_github_token(primary, fallback) else {
            return Ok(Self::Anonymous);
        };
        if !token.bytes().all(|b| b.is_ascii_graphic()) {
            return Err(Error::InvalidCredential);
        }
        let mut header = HeaderValue::from_str(&format!("Bearer {token}"))
            .map_err(|_| Error::InvalidCredential)?;
        header.set_sensitive(true);
        Ok(Self::Bearer(header))
    }
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Error {
    InvalidRepository,
    UnsupportedVisibility,
    IdentityMismatch,
    InvalidCredential,
    AuthenticationRejected,
    PermissionDenied,
    NotFound,
    PrimaryLimit { search: bool, seconds: Option<u64> },
    SecondaryLimit(u64),
    Network,
    Timeout,
    InvalidResponse,
    TooLarge(u64),
    Incomplete,
    UnexpectedRedirect,
    Http(u16),
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        use Error::*;
        match self {
            InvalidRepository => f.write_str("Invalid repository target. Use owner/repo or https://github.com/owner/repo."),
            UnsupportedVisibility => f.write_str("HECATE requires a confirmed public GitHub repository. Check its visibility."),
            IdentityMismatch => f.write_str("GitHub repository identity changed or is inconsistent. Check the current owner and repository URL."),
            InvalidCredential => f.write_str("Invalid GitHub credential configuration. Check GITHUB_TOKEN and GH_TOKEN."),
            AuthenticationRejected => f.write_str("GitHub denied access. Check whether your token is valid or expired."),
            PermissionDenied => f.write_str("GitHub denied access. Check repository visibility and token permissions."),
            NotFound => f.write_str("GitHub repository or resource was not found or is inaccessible."),
            PrimaryLimit {search, seconds} => {
                let resource = if *search {"search"} else {"core"};
                write!(f, "GitHub's {resource} rate limit leaves too few requests for this check. ")?;
                match seconds {
                    Some(n) => write!(f, "Retry in {n} seconds."),
                    None => f.write_str("Retry after the quota resets."),
                }
            }
            SecondaryLimit(n) => write!(f, "GitHub's secondary rate limit paused requests. Retry in {n} seconds."),
            Network => f.write_str("GitHub network request failed. Check your connection."),
            Timeout => f.write_str("GitHub request timed out. Retry later."),
            InvalidResponse => f.write_str("Could not decode or validate the GitHub API response."),
            TooLarge(n) => write!(f, "GitHub response exceeds the {n} byte limit"),
            Incomplete => f.write_str("GitHub response was incomplete. Retry later."),
            UnexpectedRedirect => f.write_str("Unexpected GitHub destination or redirect. Check the current repository URL."),
            Http(status) => write!(f, "GitHub API returned HTTP {status}. Retry later."),
        }
    }
}

impl From<Error> for String {
    fn from(value: Error) -> Self {
        value.to_string()
    }
}

fn destination(url: &Url, origin: &str) -> bool {
    url.origin().ascii_serialization() == origin
        && url.username().is_empty()
        && url.password().is_none()
        && url.fragment().is_none()
}

fn network(error: reqwest::Error) -> Error {
    if error.is_timeout() {
        Error::Timeout
    } else {
        Error::Network
    }
}

fn remaining(deadline: Instant) -> Result<Duration, Error> {
    deadline
        .checked_duration_since(Instant::now())
        .filter(|d| !d.is_zero())
        .ok_or(Error::Timeout)
}

impl GitHubClient {
    pub(super) fn request(&self, url: &str) -> Result<Response, Error> {
        self.send(url, false)
    }

    pub(super) fn send(&self, url: &str, archive: bool) -> Result<Response, Error> {
        self.send_until(url, archive, Instant::now() + TIMEOUT)
    }

    pub(super) fn send_until(
        &self,
        url: &str,
        archive: bool,
        deadline: Instant,
    ) -> Result<Response, Error> {
        let url = Url::parse(url).map_err(|_| Error::InvalidRepository)?;
        if !destination(&url, &self.api_base) {
            return Err(Error::UnexpectedRedirect);
        }
        let search = url.path().starts_with("/search/");
        self.check_budget(search, 1)?;
        let mut request = self
            .http
            .get(url)
            .header(USER_AGENT, "hecate-repository-intelligence")
            .header(ACCEPT, "application/vnd.github+json");
        if let Authentication::Bearer(token) = &self.auth {
            request = request.header(AUTHORIZATION, token.clone());
        }
        // The blocking client's default alone restarts its wait on each body read.
        let response = request
            .timeout(remaining(deadline)?)
            .send()
            .map_err(network)?;
        let status = response.status();
        if status.is_redirection() {
            if !archive || status.as_u16() != 302 {
                return Err(Error::UnexpectedRedirect);
            }
            self.observe(search, &response)?;
            let target = response
                .headers()
                .get(LOCATION)
                .and_then(|h| h.to_str().ok())
                .and_then(|s| Url::parse(s).ok())
                .ok_or(Error::UnexpectedRedirect)?;
            drop(response);
            return self.download(target, deadline);
        }
        if status.is_success() {
            self.observe(search, &response)?;
            return if status.as_u16() == 200 {
                Ok(response)
            } else {
                Err(Error::Incomplete)
            };
        }
        let headers = response.headers().clone();
        let bytes =
            read_response_limited(response, MAX_GITHUB_ERROR_RESPONSE_BYTES).unwrap_or_default();
        let body = serde_json::from_slice::<serde_json::Value>(&bytes).unwrap_or_default();
        self.limits.lock().unwrap().observe(
            search,
            status.as_u16(),
            &headers,
            body["message"].as_str().unwrap_or_default(),
            limits::now(),
        )?;
        Err(match status.as_u16() {
            401 => Error::AuthenticationRejected,
            403 => Error::PermissionDenied,
            404 => Error::NotFound,
            code => Error::Http(code),
        })
    }

    // Exactly one archive hop, with a new request and no API credentials.
    pub(super) fn download(&self, target: Url, deadline: Instant) -> Result<Response, Error> {
        if !destination(&target, &self.archive_origin) {
            return Err(Error::UnexpectedRedirect);
        }
        let download = self
            .http
            .get(target)
            .header(USER_AGENT, "hecate-repository-intelligence")
            .timeout(remaining(deadline)?)
            .send()
            .map_err(network)?;
        match download.status().as_u16() {
            200 => Ok(download),
            300..=399 => Err(Error::UnexpectedRedirect),
            401 => Err(Error::AuthenticationRejected),
            403 => Err(Error::PermissionDenied),
            404 => Err(Error::NotFound),
            206 => Err(Error::Incomplete),
            code => Err(Error::Http(code)),
        }
    }

    fn observe(&self, search: bool, response: &Response) -> Result<(), Error> {
        self.limits.lock().unwrap().observe(
            search,
            response.status().as_u16(),
            response.headers(),
            "",
            limits::now(),
        )
    }
}
