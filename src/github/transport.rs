use super::{
    GitHubClient, MAX_GITHUB_ERROR_RESPONSE_BYTES, TokenSource, limits, read_response_limited,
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
    Bearer(TokenSource, HeaderValue),
}

impl Authentication {
    pub(super) fn environment() -> Result<Self, Error> {
        Self::from_environment(|key| std::env::var_os(key))
    }

    pub(super) fn from_environment(
        get: impl Fn(&str) -> Option<std::ffi::OsString>,
    ) -> Result<Self, Error> {
        let Some((source, token)) = select_github_token(get)? else {
            return Ok(Self::Anonymous);
        };
        if !token.bytes().all(|b| b.is_ascii_graphic()) {
            return Err(Error::InvalidCredential);
        }
        let mut header = HeaderValue::from_str(&format!("Bearer {token}"))
            .map_err(|_| Error::InvalidCredential)?;
        header.set_sensitive(true);
        Ok(Self::Bearer(source, header))
    }
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Error {
    InvalidRepository,
    UnsupportedVisibility,
    IdentityMismatch,
    InvalidCredential,
    AuthenticationRejected,
    AnonymousDenied,
    ArchiveDenied,
    PermissionDenied,
    NotFound,
    PrimaryLimit {
        search: bool,
        seconds: Option<u64>,
        anonymous: bool,
    },
    SecondaryLimit(u64),
    TemporaryRestriction(u64),
    Network,
    Timeout,
    InvalidResponse,
    TooLarge(u64),
    Incomplete,
    UnexpectedRedirect,
    Http(u16),
}

impl Error {
    pub(super) fn for_anonymous_request(mut self, is_anonymous: bool) -> Self {
        if let Self::PrimaryLimit { anonymous, .. } = &mut self {
            *anonymous = is_anonymous;
        }
        self
    }
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        use Error::*;
        match self {
            InvalidRepository => f.write_str("Invalid repository target. Use owner/repo or https://github.com/owner/repo."),
            UnsupportedVisibility => f.write_str("HECATE requires a confirmed public GitHub repository. Check its visibility."),
            IdentityMismatch => f.write_str("GitHub repository identity changed or is inconsistent. Check the current owner and repository URL."),
            InvalidCredential => f.write_str("Invalid GitHub credential configuration. Use hecate github for steps to clear both variables or replace the token."),
            AuthenticationRejected => f.write_str("GitHub rejected the configured token. Run hecate github for replacement or removal instructions."),
            AnonymousDenied => f.write_str("GitHub denied access to this anonymous request. Check that the resource is public. For optional token setup, run hecate github."),
            ArchiveDenied => f.write_str("GitHub denied access to the public source archive. Check the repository's visibility and retry later."),
            PermissionDenied => f.write_str("GitHub denied access to this resource. Check that it is public and accessible to you."),
            NotFound => f.write_str("GitHub resource not found or inaccessible. Check the repository URL, issue or pull request number and public visibility."),
            PrimaryLimit {search, seconds, anonymous} => {
                let resource = if *search {"search"} else {"core"};
                write!(f, "GitHub's {resource} rate limit leaves too few requests. ")?;
                match seconds {
                    Some(n) => write!(f, "Wait at least {n} seconds before retrying."),
                    None => f.write_str("Retry after the quota resets."),
                }?;
                if *anonymous {
                    f.write_str(" A token may increase your allowance. Run hecate github for setup.")?;
                }
                Ok(())
            }
            SecondaryLimit(n) => write!(f, "GitHub's secondary rate limit paused requests. Wait at least {n} seconds before retrying."),
            TemporaryRestriction(n) => write!(f, "GitHub temporarily restricted requests. Wait at least {n} seconds before retrying."),
            Network => f.write_str("GitHub network request failed. Check your connection."),
            Timeout => f.write_str("GitHub request timed out. Retry later."),
            InvalidResponse => f.write_str("HECATE could not read or decode GitHub's response. Retry later."),
            TooLarge(n) => write!(f, "GitHub response exceeds the {n} byte limit. Review this resource on GitHub."),
            Incomplete => f.write_str("GitHub response was incomplete. Retry later."),
            UnexpectedRedirect => f.write_str("Unexpected GitHub destination or redirect. Check the current repository URL."),
            Http(status @ 500..=599) => write!(f, "GitHub could not complete the request (HTTP {status}). Retry later."),
            Http(status) => write!(f, "GitHub returned HTTP {status}. Check the request before retrying."),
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
        let sent_token = if let Authentication::Bearer(_, token) = &self.auth {
            request = request.header(AUTHORIZATION, token.clone());
            true
        } else {
            false
        };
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
        self.limits
            .lock()
            .unwrap()
            .observe(
                search,
                status.as_u16(),
                &headers,
                body["message"].as_str().unwrap_or_default(),
                limits::now(),
            )
            .map_err(|e| e.for_anonymous_request(!sent_token))?;
        Err(match status.as_u16() {
            401 if sent_token => Error::AuthenticationRejected,
            401 => Error::AnonymousDenied,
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
        // The archive host can request a pause without changing the API's quota.
        let retry = limits::retry_after(download.headers());
        match download.status().as_u16() {
            200 => Ok(download),
            300..=399 => Err(Error::UnexpectedRedirect),
            code if code == 429 || (code == 403 && retry.is_some()) => {
                Err(Error::TemporaryRestriction(retry.unwrap_or(60).max(1)))
            }
            401 | 403 => Err(Error::ArchiveDenied),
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
