//! Only quota information spans investigations. Response data belongs to one client.
use reqwest::header::HeaderMap;
use std::time::{SystemTime, UNIX_EPOCH};

pub(super) fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

#[derive(Default, Debug)]
struct Budget {
    remaining: Option<u64>,
    reset: Option<u64>,
}

#[derive(Default, Debug)]
pub(super) struct Limits {
    core: Budget,
    search: Budget,
    secondary_until: u64,
}

impl Limits {
    fn budget(&mut self, search: bool, now: u64) -> &mut Budget {
        let b = if search {
            &mut self.search
        } else {
            &mut self.core
        };
        if b.reset.is_some_and(|end| end <= now) {
            *b = Budget::default();
        }
        b
    }

    pub(super) fn check(&mut self, search: bool, needed: u64, now: u64) -> Result<(), String> {
        if self.secondary_until > now {
            return Err(format!(
                "GitHub's secondary rate limit paused requests. Retry in {} seconds.",
                self.secondary_until - now
            ));
        }
        let b = self.budget(search, now);
        if b.remaining.is_some_and(|n| n < needed) {
            let resource = if search { "search" } else { "core" };
            let retry = b.reset.map_or_else(
                || "Retry after the quota resets.".to_string(),
                |end| format!("Retry in {} seconds.", end - now),
            );
            return Err(format!(
                "GitHub's {resource} rate limit leaves too few requests for this check. {retry}"
            ));
        }
        Ok(())
    }

    pub(super) fn observe(
        &mut self,
        search: bool,
        status: u16,
        h: &HeaderMap,
        message: &str,
        now: u64,
    ) -> Result<(), String> {
        let header = |name: &str| h.get(name).and_then(|v| v.to_str().ok());
        let number = |name: &str| header(name).and_then(|v| v.parse::<u64>().ok());
        let search = match header("x-ratelimit-resource") {
            Some("search") => true,
            Some("core") => false,
            _ => search,
        };
        let remaining = number("x-ratelimit-remaining");
        let reset = number("x-ratelimit-reset").filter(|end| *end > now);
        let retry = number("retry-after");
        let b = self.budget(search, now);
        if let Some(n) = remaining {
            b.remaining = Some(n);
            b.reset = reset.or(b.reset);
        } else if let Some(n) = &mut b.remaining {
            *n = n.saturating_sub(1);
        }
        if b.remaining == Some(0) && b.reset.is_none() {
            b.reset = Some(now.saturating_add(60));
        }
        if !matches!(status, 403 | 429) {
            return Ok(());
        }
        let message = message.to_ascii_lowercase();
        let secondary =
            message.contains("secondary rate limit") || message.contains("abuse detection");
        let primary = remaining == Some(0) || message.contains("api rate limit exceeded");
        if primary {
            b.remaining = Some(0);
            b.reset = Some(
                reset
                    .or(b.reset)
                    .unwrap_or(now.saturating_add(60))
                    .max(now.saturating_add(retry.unwrap_or(0))),
            );
        }
        if secondary || (!primary && (status == 429 || retry.is_some())) {
            self.secondary_until = now.saturating_add(retry.unwrap_or(60).max(1));
            if primary {
                self.secondary_until = self.secondary_until.max(reset.unwrap_or(0));
            }
        } else if !primary {
            return Ok(());
        }
        self.check(search, 1, now)
    }

    pub(super) fn remaining(&self) -> (Option<u64>, Option<u64>) {
        (self.core.remaining, self.search.remaining)
    }
}
