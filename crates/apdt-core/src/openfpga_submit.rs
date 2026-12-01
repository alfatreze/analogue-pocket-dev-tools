//! openFPGA Library (`openfpga-library/analogue-pocket`) submission formatting
//! and repository validation matching `.github/ISSUE_TEMPLATE/new-core.yml`.

use crate::{ErrorCode, TauError};

pub const LIBRARY_REPO: &str = "openfpga-library/analogue-pocket";
pub const TEMPLATE_NAME: &str = "new-core.yml";

#[derive(Debug, Clone, PartialEq, Eq, Default)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(default))]
pub struct SubmissionDraft {
    /// Canonical `owner/repo` or full `https://github.com/owner/repo` URL.
    pub repository: String,
    /// Optional human title suffix; falls back to `<shortname>` or `<owner/repo>`.
    pub title: String,
    /// Optional RegEx pattern when the GitHub release contains multiple assets.
    pub asset_filter: Option<String>,
    /// Optional repository file path if the core is distributed inside the repo tree instead of Releases.
    pub content_path: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct FormattedSubmission {
    pub repository: String,
    pub issue_title: String,
    pub issue_body: String,
    pub browser_url: String,
}

fn valid_segment(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 100
        && !s.starts_with('.')
        && !s.ends_with('.')
        && !s.contains("..")
        && s.chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
}

/// Extracts canonical `owner/repo` from a GitHub URL, SSH path, or `owner/repo` slug.
pub fn parse_github_repo(raw: &str) -> Option<String> {
    let trimmed = raw.trim().trim_end_matches('/');
    if trimmed.is_empty() {
        return None;
    }
    let tail = if let Some(rest) = trimmed
        .strip_prefix("https://github.com/")
        .or_else(|| trimmed.strip_prefix("http://github.com/"))
        .or_else(|| trimmed.strip_prefix("git@github.com:"))
    {
        rest
    } else if !trimmed.contains("://") && !trimmed.contains(':') {
        trimmed
    } else {
        return None;
    };

    let parts: Vec<&str> = tail.split('/').filter(|p| !p.is_empty()).collect();
    if parts.len() < 2 {
        return None;
    }
    let owner = parts[0];
    let repo = parts[1].strip_suffix(".git").unwrap_or(parts[1]);
    if valid_segment(owner) && valid_segment(repo) {
        Some(format!("{owner}/{repo}"))
    } else {
        None
    }
}

/// Formats an issue title and markdown body matching `openfpga-library/analogue-pocket`'s
/// `.github/ISSUE_TEMPLATE/new-core.yml` automated parser.
pub fn format_new_core_issue(draft: &SubmissionDraft) -> Result<(String, String), TauError> {
    let repo = parse_github_repo(&draft.repository).ok_or_else(|| {
        TauError::e(
            ErrorCode::InvalidPathReference,
            "Enter a valid GitHub repository as owner/repo or https://github.com/owner/repo.",
        )
    })?;

    let suffix = if !draft.title.trim().is_empty() {
        draft.title.trim().to_string()
    } else {
        repo.clone()
    };
    let title = format!("[New Core]: {suffix}");

    let filter = draft
        .asset_filter
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("_No response_");
    let path = draft
        .content_path
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("_No response_");

    let body = format!(
        "### GitHub Repository\n\n{repo}\n\n### Asset Filter\n\n{filter}\n\n### Path\n\n{path}\n"
    );
    Ok((title, body))
}

fn pct_encode(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    for b in raw.as_bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~') {
            out.push(*b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

/// Builds a pre-filled `github.com/openfpga-library/analogue-pocket/issues/new` URL
/// for submitting in a browser without storing a token.
pub fn prefilled_browser_url(draft: &SubmissionDraft) -> Result<String, TauError> {
    let repo = parse_github_repo(&draft.repository).ok_or_else(|| {
        TauError::e(
            ErrorCode::InvalidPathReference,
            "Enter a valid GitHub repository as owner/repo or https://github.com/owner/repo.",
        )
    })?;
    let (title, _) = format_new_core_issue(draft)?;
    let mut url = format!(
        "https://github.com/{LIBRARY_REPO}/issues/new?template={TEMPLATE_NAME}&title={}&repository={}",
        pct_encode(&title),
        pct_encode(&repo),
    );
    if let Some(filter) = draft
        .asset_filter
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        url.push_str("&asset-filter=");
        url.push_str(&pct_encode(filter));
    }
    if let Some(path) = draft
        .content_path
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        url.push_str("&content-path=");
        url.push_str(&pct_encode(path));
    }
    Ok(url)
}

pub fn prepare_submission(draft: &SubmissionDraft) -> Result<FormattedSubmission, TauError> {
    let repo = parse_github_repo(&draft.repository).ok_or_else(|| {
        TauError::e(
            ErrorCode::InvalidPathReference,
            "Enter a valid GitHub repository as owner/repo or https://github.com/owner/repo.",
        )
    })?;
    let (issue_title, issue_body) = format_new_core_issue(draft)?;
    let browser_url = prefilled_browser_url(draft)?;
    Ok(FormattedSubmission {
        repository: repo,
        issue_title,
        issue_body,
        browser_url,
    })
}
