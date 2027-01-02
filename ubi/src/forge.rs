use crate::{forgejo, github, gitlab, ubi::Asset};
use anyhow::{anyhow, Context, Result};
use log::{debug, warn};
use reqwest::{
    header::{HeaderValue, ACCEPT, AUTHORIZATION, LINK},
    Client, RequestBuilder, Response,
};
use serde::Deserialize;
use std::env;
use url::Url;

// We ask for 100 releases per page, so on GitHub and GitLab this looks at the most recent 1,000
// releases. Forgejo caps the page size at its `MAX_RESPONSE_ITEMS` setting, which is 50 by default,
// so there it's usually 500. Without a token, GitHub only allows 60 requests an hour, so we keep
// this low enough that one run can't use up that limit.
const MAX_RELEASE_LIST_PAGES: usize = 10;

// It'd be nice to use clap::ValueEnum here, but then we'd need to add clap as a dependency for the
// library code, which would be annoying for downstream users who just want to use the library.
#[derive(
    strum::AsRefStr, Clone, Debug, Default, strum::EnumString, PartialEq, Eq, strum::VariantNames,
)]
#[allow(clippy::module_name_repetitions)]
pub enum ForgeType {
    #[strum(serialize = "forgejo")]
    Forgejo,
    #[strum(serialize = "github")]
    #[default]
    GitHub,
    #[strum(serialize = "gitlab")]
    GitLab,
}

pub(crate) struct Forge {
    project_name: String,
    tag: Option<String>,
    api_base_url: Url,
    token: Option<String>,
    #[allow(clippy::struct_field_names)] // We can't call this `type`.
    forge_type: ForgeType,
}

// Debug output ends up in logs and panic messages, so we hide the token.
impl std::fmt::Debug for Forge {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Forge")
            .field("project_name", &self.project_name)
            .field("tag", &self.tag)
            .field("api_base_url", &self.api_base_url)
            .field("token", &redacted(self.token.as_deref()))
            .field("forge_type", &self.forge_type)
            .finish()
    }
}

pub(crate) fn redacted(token: Option<&str>) -> Option<&'static str> {
    token.map(|_| "<redacted>")
}

unsafe impl Send for Forge {}
unsafe impl Sync for Forge {}

// Unified release structure that works for both GitHub and GitLab
// using serde attributes to handle the differences
#[derive(Debug, Deserialize)]
struct Release {
    // Accept both "published_at" (GitHub) and "released_at" (GitLab)
    // This is null for a GitHub draft release, which is only listed when the token has push
    // access.
    #[serde(alias = "published_at", alias = "released_at")]
    date: Option<jiff::Timestamp>,

    // Whoever creates a GitLab release can set `released_at` to any date, but the server sets this
    // itself. We use the later of the two so a backdated release can't pass `--min-age-days`. We
    // only use this for GitLab. See `Release::age_date`.
    created_at: Option<jiff::Timestamp>,

    // Handle both direct array (GitHub) and nested object (GitLab)
    #[serde(deserialize_with = "deserialize_assets")]
    assets: Vec<Asset>,

    // GitHub and Forgejo send this. GitLab has no prerelease flag, so it is always false there.
    #[serde(default)]
    prerelease: bool,

    // GitHub and Forgejo send this. GitLab has no drafts.
    #[serde(default)]
    draft: bool,

    // Every forge sends this. A GitHub release attestation names the tag it was made for, so we
    // need it to check one.
    #[serde(default)]
    tag_name: Option<String>,

    // Only GitHub sends this. GitHub makes a signed attestation for every immutable release, so
    // when this is true we know there has to be one.
    #[serde(default)]
    immutable: bool,
}

// The parts of a release that we use after we have picked which release to install from.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct ReleaseAssets {
    pub(crate) tag: Option<String>,
    pub(crate) immutable: bool,
    pub(crate) assets: Vec<Asset>,
}

// Custom deserializer to handle both GitHub's direct array and GitLab's nested structure
fn deserialize_assets<'de, D>(deserializer: D) -> Result<Vec<Asset>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    #[derive(Deserialize)]
    #[serde(untagged)]
    enum AssetsFormat {
        Direct(Vec<Asset>),
        Nested { links: Vec<Asset> },
    }

    match AssetsFormat::deserialize(deserializer)? {
        AssetsFormat::Direct(assets) => Ok(assets),
        AssetsFormat::Nested { links } => Ok(links),
    }
}

impl Forge {
    pub(crate) async fn fetch_assets(&self, client: &Client) -> Result<ReleaseAssets> {
        debug!("Fetching assets for project `{}`", self.project_name);
        let response = self.make_release_info_request(client).await?;
        Ok(response
            .json::<Release>()
            .await
            .context("failed to parse release JSON response")?
            .into())
    }

    pub(crate) async fn fetch_assets_with_min_age(
        &self,
        client: &Client,
        min_age_days: u32,
    ) -> Result<ReleaseAssets> {
        debug!(
            "Fetching assets for project `{}` with minimum age of {min_age_days} days",
            self.project_name
        );

        // The CLI accepts any `u32`, and a big enough value goes past the earliest date jiff can
        // represent, so we return an error for that. We subtract hours because a `Timestamp` has
        // no time zone, so jiff won't do arithmetic on it in days. A day here is always 24 hours.
        let min_date = jiff::Timestamp::now()
            .checked_sub(jiff::SignedDuration::from_hours(
                24 * i64::from(min_age_days),
            ))
            .map_err(|_| anyhow!("{min_age_days} days is too far in the past"))?;
        self.fetch_assets_released_by(client, min_date, min_age_days)
            .await
    }

    // This is split out so tests can pass a fixed cutoff. Otherwise the clock moves on between the
    // test dating a release and this reading the clock, so a release can never be exactly at the
    // cutoff, and the test can't tell `<=` from `<`.
    async fn fetch_assets_released_by(
        &self,
        client: &Client,
        min_date: jiff::Timestamp,
        min_age_days: u32,
    ) -> Result<ReleaseAssets> {
        let mut url = Some(
            self.forge_type
                .releases_list_url(&self.project_name, self.api_base_url.clone()),
        );
        let mut pages = 0;
        while let Some(page_url) = url.take() {
            // A cap keeps a forge that keeps returning `next` links from sending us into an
            // endless loop.
            if pages == MAX_RELEASE_LIST_PAGES {
                debug!("Stopping after {MAX_RELEASE_LIST_PAGES} pages of releases");
                break;
            }
            pages += 1;

            let (releases, next_url) = self.fetch_releases_page(client, page_url).await?;
            for release in releases {
                // A draft has not been published, so it is not something the normal path would
                // ever install.
                if release.draft {
                    debug!("Skipping draft release");
                    continue;
                }
                let Some(date) = release.age_date(&self.forge_type) else {
                    debug!("Skipping release with no publish date");
                    continue;
                };
                // The normal path asks for the latest release, which is never a prerelease, so
                // this path has to skip them to match.
                if release.prerelease {
                    debug!("Skipping prerelease from {date}");
                    continue;
                }
                if date <= min_date {
                    debug!("Found release from {date} (older than {min_age_days} days)");
                    return Ok(release.into());
                }
            }
            url = next_url.and_then(|next| self.next_page_on_our_origin(next));
        }

        let page_word = if pages == 1 { "page" } else { "pages" };
        Err(anyhow!(
            "No releases found older than {min_age_days} days after looking at {pages} {page_word} \
             of releases"
        ))
    }

    async fn fetch_releases_page(
        &self,
        client: &Client,
        url: Url,
    ) -> Result<(Vec<Release>, Option<Url>)> {
        let resp = self
            .make_api_request(client, url, "Getting releases list")
            .await?;
        let next_url = Self::next_page_url(&resp);

        let releases = resp
            .json::<Vec<Release>>()
            .await
            .context("failed to parse releases list JSON response")?;
        Ok((releases, next_url))
    }

    pub(crate) fn next_page_url(resp: &Response) -> Option<Url> {
        let next = resp
            .headers()
            .get_all(LINK)
            .iter()
            .filter_map(|v| v.to_str().ok())
            .find_map(next_link)?;
        // The link may be relative, so we resolve it against the URL of the page that sent it.
        resp.url().join(next).ok()
    }

    // Every API request carries the token, so we only follow a `next` link that stays on the
    // API's origin. A link to another origin can come from a self-hosted forge that is set up with
    // a different URL than the one we reach it at. We only get here when we need another page, so
    // the user needs to know that we are not looking at it.
    pub(crate) fn next_page_on_our_origin(&self, next: Url) -> Option<Url> {
        if next.origin() == self.api_base_url.origin() {
            Some(next)
        } else {
            warn!(
                "Not looking at more releases, because the link to the next page of releases, \
                 `{next}`, does not have the same scheme, host, and port as the API base URL, `{}`",
                self.api_base_url,
            );
            None
        }
    }

    async fn make_release_info_request(&self, client: &Client) -> Result<Response> {
        let url = self.forge_type.release_info_url(
            &self.project_name,
            self.api_base_url.clone(),
            self.tag.as_deref(),
        );
        self.make_api_request(client, url, "Getting release info")
            .await
    }

    async fn make_api_request(
        &self,
        client: &Client,
        url: Url,
        log_message: &str,
    ) -> Result<Response> {
        let resp = self
            .send_api_request(client, url.clone(), log_message)
            .await?;
        resp.error_for_status()
            .with_context(|| format!("HTTP request to {url} returned an error status"))
    }

    // This returns the response whatever its status is, for a caller that treats some error
    // statuses as an answer.
    pub(crate) async fn send_api_request(
        &self,
        client: &Client,
        url: Url,
        log_message: &str,
    ) -> Result<Response> {
        debug!("{log_message} from `{url}`");

        let mut req_builder = client.get(url.clone()).header(
            ACCEPT,
            HeaderValue::from_str("application/json")
                .context("failed to create header value for Accept header")?,
        );
        req_builder = self.maybe_add_token_header(req_builder)?;
        let req = req_builder
            .build()
            .with_context(|| format!("failed to build HTTP request for {url}"))?;
        client
            .execute(req)
            .await
            .with_context(|| format!("failed to execute HTTP request to {url}"))
    }

    // A release asset link or a `--url` can point at any host, and the token belongs to the forge,
    // so we only send it to the forge's API and project origins. Comparing whole origins, not just
    // hosts, also keeps the token off a plain `http` URL for a forge that is served over `https`.
    pub(crate) fn maybe_add_token_header_for_download(
        &self,
        url: &Url,
        req_builder: RequestBuilder,
    ) -> Result<RequestBuilder> {
        if self.is_forge_url(url) {
            return self.maybe_add_token_header(req_builder);
        }
        if self.token.is_some() {
            debug!(
                "Not adding token to download request because {url} is not on the {} origin.",
                self.forge_type.forge_name()
            );
        }
        Ok(req_builder)
    }

    pub(crate) fn maybe_add_token_header(
        &self,
        mut req_builder: RequestBuilder,
    ) -> Result<RequestBuilder> {
        if let Some(token) = self.token.as_deref() {
            debug!("Adding token to {} request.", self.forge_type.forge_name());
            let bearer = format!("Bearer {token}");
            let mut auth_val = HeaderValue::from_str(&bearer)
                .context("failed to create header value for Authorization header")?;
            auth_val.set_sensitive(true);
            req_builder = req_builder.header(AUTHORIZATION, auth_val);
        } else {
            debug!("No token given.");
        }
        Ok(req_builder)
    }

    #[cfg(feature = "attestations")]
    pub(crate) fn project_name(&self) -> &str {
        &self.project_name
    }

    #[cfg(feature = "attestations")]
    pub(crate) fn api_base_url(&self) -> &Url {
        &self.api_base_url
    }

    // The tag the caller asked for, if any.
    #[cfg(feature = "attestations")]
    pub(crate) fn requested_tag(&self) -> Option<&str> {
        self.tag.as_deref()
    }

    // GitHub Enterprise Server has no attestation API, and a GHE.com tenant signs with its own
    // trust root, so the GitHub attestation checks only work for github.com itself.
    #[cfg(feature = "attestations")]
    pub(crate) fn is_github_dot_com(&self) -> bool {
        self.forge_type == ForgeType::GitHub
            && self.api_base_url.origin() == github::DEFAULT_API_BASE_URL.origin()
    }

    // A GitLab server that someone hosts themselves gives its CI jobs tokens from its own issuer,
    // so what we know about who signs for a project on gitlab.com does not hold there.
    #[cfg(feature = "attestations")]
    pub(crate) fn is_gitlab_dot_com(&self) -> bool {
        self.forge_type == ForgeType::GitLab
            && self.api_base_url.origin() == gitlab::DEFAULT_API_BASE_URL.origin()
    }

    fn is_forge_url(&self, url: &Url) -> bool {
        let origin = url.origin();
        if origin == self.api_base_url.origin() {
            return true;
        }
        // The public project site, like github.com, only belongs to the same forge as the API when
        // the API is that forge's default. With a custom API base URL, like a GitHub Enterprise
        // server, the token is for that server, and github.com must not get it.
        self.api_base_url.origin() == self.forge_type.api_base_url().origin()
            && origin == self.forge_type.project_base_url().origin()
    }
}

impl ForgeType {
    pub(crate) fn from_url(url: &Url) -> ForgeType {
        let Some(domain) = url.domain() else {
            return ForgeType::default();
        };

        if Some(domain) == forgejo::PROJECT_BASE_URL.domain() {
            ForgeType::Forgejo
        } else if Some(domain) == gitlab::PROJECT_BASE_URL.domain() {
            ForgeType::GitLab
        } else {
            ForgeType::default()
        }
    }

    pub(crate) fn parse_project_name_from_url(&self, url: &Url, from: &str) -> Result<String> {
        match self {
            ForgeType::Forgejo | ForgeType::GitHub => {
                github::parse_project_name_from_url(url, from)
            }
            ForgeType::GitLab => gitlab::parse_project_name_from_url(url, from),
        }
    }

    pub(crate) fn project_base_url(&self) -> Url {
        match self {
            ForgeType::Forgejo => forgejo::PROJECT_BASE_URL.clone(),
            ForgeType::GitHub => github::PROJECT_BASE_URL.clone(),
            ForgeType::GitLab => gitlab::PROJECT_BASE_URL.clone(),
        }
    }

    pub(crate) fn api_base_url(&self) -> Url {
        match self {
            ForgeType::Forgejo => forgejo::DEFAULT_API_BASE_URL.clone(),
            ForgeType::GitHub => github::DEFAULT_API_BASE_URL.clone(),
            ForgeType::GitLab => gitlab::DEFAULT_API_BASE_URL.clone(),
        }
    }

    pub(crate) fn env_var_names(&self) -> &'static [&'static str] {
        match self {
            ForgeType::Forgejo => &["CODEBERG_TOKEN", "FORGEJO_TOKEN"],
            ForgeType::GitHub => &["GITHUB_TOKEN"],
            ForgeType::GitLab => &["CI_JOB_TOKEN", "GITLAB_TOKEN"],
        }
    }

    pub(crate) fn forge_name(&self) -> &'static str {
        match self {
            ForgeType::Forgejo => "Forgejo",
            ForgeType::GitHub => "GitHub",
            ForgeType::GitLab => "GitLab",
        }
    }

    pub(crate) fn new_forge(
        self,
        project_name: String,
        tag: Option<String>,
        api_base: Option<String>,
        mut token: Option<String>,
    ) -> Result<Forge> {
        let api_base_url = if let Some(api_base) = api_base {
            let mut url = Url::parse(&api_base)
                .with_context(|| format!("failed to parse API base URL: {api_base}"))?;
            // A value like `localhost:8080` parses with `localhost` as the scheme. We can't add API
            // paths to a URL like that, so we reject it here instead of panicking later.
            if !matches!(url.scheme(), "http" | "https") {
                return Err(anyhow!(
                    "API base URL {api_base} must be an http or https URL"
                ));
            }
            // We add the API paths as new path segments, so a trailing `/` would end up as `//`.
            // `pop_if_empty` only drops one empty segment, so we repeat it for a URL that ends in
            // more than one `/`. The root path is always `/`, so we stop there.
            while url.path().len() > 1 && url.path().ends_with('/') {
                url.path_segments_mut()
                    .expect("http and https URLs always have path segments")
                    .pop_if_empty();
            }
            url
        } else {
            self.api_base_url()
        };

        // A caller that reads its own token from somewhere can hand us an empty string just as
        // easily as an env var can be set to one, and it fails the same way.
        token = token.filter(|t| !t.is_empty());

        if token.is_none() {
            for name in self.env_var_names() {
                // An empty value is treated as no token at all. Otherwise we'd send an
                // "Authorization: Bearer " header, which the forge rejects. This happens when
                // something forwards the variable without having a value for it, like a dev
                // container passing the host's environment through.
                token = env::var(name).ok().filter(|t| !t.is_empty());
                if token.is_some() {
                    debug!(
                        "Using {} token from the {name} environment variable.",
                        self.forge_name()
                    );
                    break;
                }
            }
        }

        Ok(Forge {
            project_name,
            tag,
            api_base_url,
            token,
            forge_type: self,
        })
    }

    fn release_info_url(&self, project_name: &str, url: Url, tag: Option<&str>) -> Url {
        match self {
            ForgeType::Forgejo | ForgeType::GitHub => {
                github::release_info_url(project_name, url, tag)
            }
            ForgeType::GitLab => gitlab::release_info_url(project_name, url, tag),
        }
    }

    fn releases_list_url(&self, project_name: &str, mut url: Url) -> Url {
        match self {
            ForgeType::Forgejo | ForgeType::GitHub => {
                // /repos/{owner}/{repo}/releases
                let mut parts = project_name.split('/');
                let owner = parts.next().unwrap();
                let repo = parts.next().unwrap();
                url.path_segments_mut()
                    .expect("could not get path segments for url")
                    .push("repos")
                    .push(owner)
                    .push(repo)
                    .push("releases");
                // We ask for as many releases per page as we can, so `--min-age-days` needs fewer
                // requests to look at the same number of releases. GitHub's maximum is 100.
                // Forgejo lowers a bigger `limit` to its own maximum.
                let name = if matches!(self, ForgeType::GitHub) {
                    "per_page"
                } else {
                    "limit"
                };
                url.query_pairs_mut().append_pair(name, "100");
                url
            }
            ForgeType::GitLab => {
                // /projects/{project}/releases
                url.path_segments_mut()
                    .expect("could not get path segments for url")
                    .push("projects")
                    .push(project_name)
                    .push("releases");
                // GitLab's maximum is 100.
                url.query_pairs_mut().append_pair("per_page", "100");
                url
            }
        }
    }
}

impl From<Release> for ReleaseAssets {
    fn from(release: Release) -> Self {
        ReleaseAssets {
            tag: release.tag_name,
            immutable: release.immutable,
            assets: release.assets,
        }
    }
}

impl Release {
    // Only GitLab lets the creator set the release date, so only there do we also look at
    // `created_at`. On GitHub, `created_at` is the date of the tagged commit, which the committer
    // controls and can even be in the future, so using it there could skip a release that is old
    // enough.
    fn age_date(&self, forge_type: &ForgeType) -> Option<jiff::Timestamp> {
        let date = self.date?;
        match (forge_type, self.created_at) {
            (ForgeType::GitLab, Some(created)) => Some(date.max(created)),
            _ => Some(date),
        }
    }
}

// Finds the `rel="next"` URL in a `Link` header value like
// `<https://example.com/x?page=2>; rel="next", <https://example.com/x?page=5>; rel="last"`.
fn next_link(header: &str) -> Option<&str> {
    split_link_header(header, ',').into_iter().find_map(|part| {
        let mut pieces = split_link_header(part, ';').into_iter();
        let target = pieces.next()?.trim();
        let is_next = pieces.any(|param| {
            let param = param.trim();
            // RFC 8288 allows spaces around `=` and says relation types are case-insensitive.
            param.split_once('=').is_some_and(|(name, value)| {
                name.trim().eq_ignore_ascii_case("rel")
                    && value
                        .trim()
                        .trim_matches('"')
                        .split_whitespace()
                        .any(|r| r.eq_ignore_ascii_case("next"))
            })
        });
        if is_next {
            target.strip_prefix('<')?.strip_suffix('>')
        } else {
            None
        }
    })
}

// Splits on `sep`, except inside the `<...>` around a URL or inside a quoted parameter value. Both
// of those can contain `,` and `;`. For example, the URL can have a path like `/team;blue/api/v4`.
// A plain `str::split` would cut such a URL in two, and then we would not find the next page.
fn split_link_header(s: &str, sep: char) -> Vec<&str> {
    let mut parts = vec![];
    let mut start = 0;
    let mut in_url = false;
    let mut in_quotes = false;
    let mut escaped = false;
    for (i, c) in s.char_indices() {
        if in_url {
            in_url = c != '>';
        } else if in_quotes {
            if escaped {
                escaped = false;
            } else if c == '\\' {
                escaped = true;
            } else if c == '"' {
                in_quotes = false;
            }
        } else if c == '<' {
            in_url = true;
        } else if c == '"' {
            in_quotes = true;
        } else if c == sep {
            parts.push(&s[start..i]);
            start = i + c.len_utf8();
        }
    }
    parts.push(&s[start..]);
    parts
}

#[cfg(test)]
mod tests {
    use super::*;
    use mockito::Server;
    use reqwest::Client;
    use serial_test::serial;
    use std::env;
    use std::ffi::OsString;
    use test_case::test_case;
    use test_log::test;

    // Debug output ends up in logs and panic messages, so it must never show the token.
    #[test]
    fn forge_debug_hides_the_token() -> Result<()> {
        let forge = ForgeType::GitHub.new_forge(
            String::from("owner/repo"),
            None,
            None,
            Some(String::from("secret-token")),
        )?;
        let debug = format!("{forge:?}");
        assert!(!debug.contains("secret-token"));
        assert!(debug.contains(r#"token: Some("<redacted>")"#));
        assert!(debug.contains("owner/repo"));

        Ok(())
    }

    // Restores the environment when it goes out of scope, including when a test returns early from
    // a `?` or a failed assertion. The hand-rolled restore this replaces sat at the end of each
    // test, so an early return skipped it and left that test's token env vars set. Nothing breaks
    // today, because every test here also removes the vars it cares about on the way in, but that
    // only holds for as long as each new test remembers to do the same.
    // The values are only ever round-tripped, so use the OsString variants. `env::vars` panics on a
    // variable that isn't valid UTF-8, which has nothing to do with what these tests are checking.
    struct EnvGuard {
        saved: Vec<(OsString, OsString)>,
    }

    impl EnvGuard {
        fn new() -> Self {
            Self {
                saved: env::vars_os().collect(),
            }
        }
    }

    impl Drop for EnvGuard {
        fn drop(&mut self) {
            // Anything the test added has to go, not just anything it changed.
            for (k, _) in env::vars_os() {
                if !self.saved.iter().any(|(saved, _)| *saved == k) {
                    env::remove_var(k);
                }
            }
            for (k, v) in &self.saved {
                env::set_var(k, v);
            }
        }
    }

    #[test(tokio::test)]
    #[serial]
    async fn forgejo_fetch_assets_without_token() -> Result<()> {
        forgejo_fetch_assets(None, None).await
    }

    #[test(tokio::test)]
    #[serial]
    async fn forgejo_fetch_assets_with_token() -> Result<()> {
        forgejo_fetch_assets(None, Some("1234")).await
    }

    #[test(tokio::test)]
    #[serial]
    async fn forgejo_fetch_assets_with_tag() -> Result<()> {
        forgejo_fetch_assets(Some("v1.0.0"), None).await
    }

    #[derive(Debug, serde::Deserialize, serde::Serialize)]
    struct ForgejoRelease {
        assets: Vec<ForgejoAsset>,
        published_at: jiff::Timestamp,
    }
    #[derive(Debug, serde::Deserialize, serde::Serialize)]
    struct ForgejoAsset {
        name: String,
        browser_download_url: Url,
    }

    async fn forgejo_fetch_assets(tag: Option<&str>, token: Option<&str>) -> Result<()> {
        let _env = EnvGuard::new();
        env::remove_var("CODEBERG_TOKEN");
        env::remove_var("FORGEJO_TOKEN");

        let asset_url = Url::parse("https://codeberg.org/repos/some/project/releases/assets/1")?;
        let assets = vec![ForgejoAsset {
            name: "asset1".to_string(),
            browser_download_url: asset_url.clone(),
        }];

        let expect_path = if let Some(tag) = tag {
            format!("/repos/some/project/releases/tags/{tag}")
        } else {
            "/repos/some/project/releases/latest".to_string()
        };
        let authorization_header_matcher = {
            if let Some(token) = token {
                mockito::Matcher::Exact(format!("Bearer {token}"))
            } else {
                mockito::Matcher::Missing
            }
        };
        let mut server = Server::new_async().await;

        let m = server
            .mock("GET", expect_path.as_str())
            .match_header("Authorization", authorization_header_matcher)
            .with_status(200)
            .with_body(serde_json::to_string(&ForgejoRelease {
                assets,
                published_at: jiff::Timestamp::now(),
            })?)
            .create_async()
            .await;

        let forge = ForgeType::Forgejo.new_forge(
            "some/project".to_string(),
            tag.map(String::from),
            Some(server.url()),
            token.map(String::from),
        )?;

        let client = Client::new();
        let got_assets = forge.fetch_assets(&client).await?;
        let expect_assets = vec![Asset {
            name: "asset1".to_string(),
            url: asset_url,
        }];
        assert_eq!(got_assets.assets, expect_assets);

        m.assert_async().await;

        Ok(())
    }

    #[test]
    #[serial]
    fn env_guard_restores_the_environment() {
        // The guard under test only covers the inner scope, so this one cleans up the setup.
        let _env = EnvGuard::new();

        env::set_var("UBI_TEST_CHANGED", "before");
        env::remove_var("UBI_TEST_ADDED");

        {
            let _env = EnvGuard::new();
            env::set_var("UBI_TEST_CHANGED", "during");
            env::set_var("UBI_TEST_ADDED", "during");
        }

        assert_eq!(
            env::var("UBI_TEST_CHANGED").ok().as_deref(),
            Some("before"),
            "a variable the test changed is put back"
        );
        assert!(
            env::var("UBI_TEST_ADDED").is_err(),
            "a variable the test added is removed"
        );
    }

    #[test]
    #[serial]
    fn empty_token_env_var_is_treated_as_no_token() -> Result<()> {
        let _env = EnvGuard::new();
        env::remove_var("CODEBERG_TOKEN");
        env::remove_var("FORGEJO_TOKEN");

        env::set_var("CODEBERG_TOKEN", "");
        let forge = ForgeType::Forgejo.new_forge("some/project".to_string(), None, None, None)?;
        assert!(
            forge.token.is_none(),
            "an empty token env var is not treated as a token"
        );

        env::set_var("CODEBERG_TOKEN", "1234");
        let forge = ForgeType::Forgejo.new_forge("some/project".to_string(), None, None, None)?;
        assert_eq!(
            forge.token.as_deref(),
            Some("1234"),
            "a non-empty token env var is still used"
        );

        Ok(())
    }

    // `--min-age-days` may have to look at many pages of releases, and without a token GitHub only
    // allows 60 requests an hour, so we ask for as many releases per page as each forge allows.
    #[test_case(&ForgeType::GitHub, "https://api.github.com/repos/o/r/releases?per_page=100" ; "github")]
    #[test_case(&ForgeType::GitLab, "https://gitlab.com/api/v4/projects/o%2Fr/releases?per_page=100" ; "gitlab")]
    #[test_case(&ForgeType::Forgejo, "https://codeberg.org/api/v1/repos/o/r/releases?limit=100" ; "forgejo")]
    fn releases_list_url(forge_type: &ForgeType, expect: &str) {
        let url = forge_type.releases_list_url("o/r", forge_type.api_base_url());
        assert_eq!(url.as_str(), expect);
    }

    #[test_case(r#"<https://x.test/a?page=2>; rel="next", <https://x.test/a?page=5>; rel="last""#, Some("https://x.test/a?page=2") ; "next first")]
    #[test_case(r#"<https://x.test/a?page=1>; rel="prev", <https://x.test/a?page=3>; rel="next""#, Some("https://x.test/a?page=3") ; "next second")]
    #[test_case(r"<https://x.test/a?page=3>; rel=next", Some("https://x.test/a?page=3") ; "unquoted rel")]
    #[test_case(r#"<https://x.test/a?page=3>; rel="next last""#, Some("https://x.test/a?page=3") ; "multiple rels")]
    #[test_case(r#"<https://x.test/a?page=1>; rel="prev", <https://x.test/a?page=1>; rel="first""#, None ; "no next")]
    #[test_case(r#"<https://x.test/a?page=3>; REL = "Next""#, Some("https://x.test/a?page=3") ; "spaces and case")]
    #[test_case(r#"</a?page=3>; rel="next""#, Some("/a?page=3") ; "relative")]
    #[test_case(r#"<https://x.test/team;blue/a?page=2>; rel="next""#, Some("https://x.test/team;blue/a?page=2") ; "semicolon in url")]
    #[test_case(r#"<https://x.test/a?ids=1,2&page=1>; rel="prev", <https://x.test/a?ids=1,2&page=3>; rel="next""#, Some("https://x.test/a?ids=1,2&page=3") ; "comma in url")]
    #[test_case(r#"<https://x.test/a?page=1>; rel="prev"; title="a, b; rel=next", <https://x.test/a?page=3>; rel="next""#, Some("https://x.test/a?page=3") ; "separators in quoted value")]
    #[test_case(r#"<https://x.test/a?page=1>; rel="prev"; title="a \" b", <https://x.test/a?page=3>; rel="next""#, Some("https://x.test/a?page=3") ; "escaped quote in quoted value")]
    #[test_case("", None ; "empty")]
    fn next_link(header: &str, expect: Option<&str>) {
        assert_eq!(super::next_link(header), expect);
    }

    // The public forge hosts are only allowed when the API base URL is that forge's default. With a
    // custom one, like a GitHub Enterprise server, the token belongs to that server, so it must not
    // go to github.com.
    #[test_case(ForgeType::GitHub, None, "https://api.github.com/repos/o/r/releases/assets/1", true ; "github api host")]
    #[test_case(ForgeType::GitHub, None, "https://github.com/o/r/releases/download/v1/x", true ; "github project host")]
    #[test_case(ForgeType::GitHub, None, "http://github.com/o/r/releases/download/v1/x", false ; "github over http")]
    #[test_case(ForgeType::GitHub, None, "https://example.com/x", false ; "github other host")]
    #[test_case(ForgeType::GitLab, None, "https://gitlab.com/o/r/-/releases/v1/downloads/x", true ; "gitlab project host")]
    #[test_case(ForgeType::Forgejo, None, "https://codeberg.org/o/r/releases/download/v1/x", true ; "forgejo project host")]
    #[test_case(ForgeType::GitHub, Some("https://ghe.example.com/api/v3"), "https://ghe.example.com/o/r/releases/download/v1/x", true ; "custom api host")]
    #[test_case(ForgeType::GitHub, Some("https://ghe.example.com/api/v3"), "https://github.com/o/r/releases/download/v1/x", false ; "custom api then github")]
    #[test_case(ForgeType::GitLab, Some("https://gitlab.example.com/api/v4"), "https://gitlab.com/o/r/-/releases/v1/downloads/x", false ; "custom api then gitlab")]
    #[test_case(ForgeType::Forgejo, Some("https://forgejo.example.com/api/v1"), "https://codeberg.org/o/r/releases/download/v1/x", false ; "custom api then codeberg")]
    fn is_forge_url(
        forge_type: ForgeType,
        api_base: Option<&str>,
        url: &str,
        expect: bool,
    ) -> Result<()> {
        let forge = forge_type.new_forge(
            "o/r".to_string(),
            None,
            api_base.map(String::from),
            Some("not-a-real-token".to_string()),
        )?;
        assert_eq!(forge.is_forge_url(&Url::parse(url)?), expect);
        Ok(())
    }

    #[test]
    fn new_forge_rejects_an_api_base_url_that_is_not_http() {
        // `host:port` parses as a URL with `host` as its scheme, and it can't take new path segments.
        let res = ForgeType::GitHub.new_forge(
            "test/project".to_string(),
            None,
            Some("localhost:8080".to_string()),
            None,
        );
        match res {
            Ok(_) => panic!("expected new_forge to fail"),
            Err(e) => assert!(
                e.to_string()
                    .contains("API base URL localhost:8080 must be an http or https URL"),
                "got error: {e}"
            ),
        }
    }

    #[test_case(ForgeType::GitHub, "http://host/", "http://host/repos/test/project/releases/latest" ; "github root")]
    #[test_case(ForgeType::GitHub, "http://host/api/v3/", "http://host/api/v3/repos/test/project/releases/latest" ; "github")]
    #[test_case(ForgeType::GitLab, "http://host/api/v4/", "http://host/api/v4/projects/test%2Fproject/releases/permalink/latest" ; "gitlab")]
    #[test_case(ForgeType::GitHub, "http://host/api/v3//", "http://host/api/v3/repos/test/project/releases/latest" ; "two slashes")]
    #[test_case(ForgeType::GitHub, "http://host///", "http://host/repos/test/project/releases/latest" ; "root with three slashes")]
    fn new_forge_handles_an_api_base_url_with_a_trailing_slash(
        forge_type: ForgeType,
        api_base: &str,
        expect: &str,
    ) -> Result<()> {
        let forge = forge_type.new_forge(
            "test/project".to_string(),
            None,
            Some(api_base.to_string()),
            Some("not-a-real-token".to_string()),
        )?;
        let url =
            forge
                .forge_type
                .release_info_url("test/project", forge.api_base_url.clone(), None);
        assert_eq!(url.as_str(), expect);
        Ok(())
    }

    #[test_case(&ForgeType::Forgejo, "Forgejo" ; "forgejo")]
    #[test_case(&ForgeType::GitHub, "GitHub" ; "github")]
    #[test_case(&ForgeType::GitLab, "GitLab" ; "gitlab")]
    fn forge_name(forge_type: &ForgeType, expect: &str) {
        assert_eq!(forge_type.forge_name(), expect);
    }

    #[test]
    fn forgejo_api_base_url() -> Result<()> {
        let url = ForgeType::Forgejo.release_info_url(
            "houseabsolute/ubi",
            Url::parse("https://codeberg.org/api/v1")?,
            None,
        );
        assert_eq!(
            url.as_str(),
            "https://codeberg.org/api/v1/repos/houseabsolute/ubi/releases/latest"
        );
        Ok(())
    }

    #[test(tokio::test)]
    #[serial]
    async fn github_fetch_assets_without_token() -> Result<()> {
        github_fetch_assets(None, None).await
    }

    #[test(tokio::test)]
    #[serial]
    async fn github_fetch_assets_with_token() -> Result<()> {
        github_fetch_assets(None, Some("ghp_fakeToken")).await
    }

    #[test(tokio::test)]
    #[serial]
    async fn github_fetch_assets_with_tag() -> Result<()> {
        github_fetch_assets(Some("v1.0.0"), None).await
    }

    async fn github_fetch_assets(tag: Option<&str>, token: Option<&str>) -> Result<()> {
        let _env = EnvGuard::new();
        env::remove_var("GITHUB_TOKEN");

        let assets = vec![Asset {
            name: "asset1".to_string(),
            url: Url::parse("https://api.github.com/repos/houseabsolute/ubi/releases/assets/1")?,
        }];

        let expect_path = if let Some(tag) = tag {
            format!("/repos/houseabsolute/ubi/releases/tags/{tag}")
        } else {
            "/repos/houseabsolute/ubi/releases/latest".to_string()
        };
        let authorization_header_matcher = {
            if let Some(token) = token {
                mockito::Matcher::Exact(format!("Bearer {token}"))
            } else {
                mockito::Matcher::Missing
            }
        };
        let mut server = Server::new_async().await;
        let m = server
            .mock("GET", expect_path.as_str())
            .match_header("Authorization", authorization_header_matcher)
            .with_status(200)
            .with_body(serde_json::to_string(&github::Release {
                assets: assets.clone(),
                published_at: jiff::Timestamp::now(),
            })?)
            .create_async()
            .await;

        let forge = ForgeType::GitHub.new_forge(
            "houseabsolute/ubi".to_string(),
            tag.map(String::from),
            Some(server.url()),
            token.map(String::from),
        )?;

        let client = Client::new();
        let got_assets = forge.fetch_assets(&client).await?;
        assert_eq!(got_assets.assets, assets);

        m.assert_async().await;

        Ok(())
    }

    // A release dated exactly at the cutoff is old enough.
    #[test(tokio::test)]
    #[serial]
    async fn fetch_assets_released_by_includes_a_release_at_the_cutoff() -> Result<()> {
        let _env = EnvGuard::new();
        env::remove_var("GITHUB_TOKEN");

        let min_date = jiff::Timestamp::now();
        let newer = Asset {
            name: "newer".to_string(),
            url: Url::parse("https://api.github.com/repos/houseabsolute/ubi/releases/assets/1")?,
        };
        let at_cutoff = Asset {
            name: "at-cutoff".to_string(),
            url: Url::parse("https://api.github.com/repos/houseabsolute/ubi/releases/assets/2")?,
        };
        let releases = vec![
            github::Release {
                assets: vec![newer],
                published_at: min_date + jiff::SignedDuration::from_nanos(1),
            },
            github::Release {
                assets: vec![at_cutoff.clone()],
                published_at: min_date,
            },
        ];

        let mut server = Server::new_async().await;
        let m = server
            .mock("GET", "/repos/houseabsolute/ubi/releases")
            .match_query(mockito::Matcher::Any)
            .with_status(200)
            .with_body(serde_json::to_string(&releases)?)
            .create_async()
            .await;

        let forge = ForgeType::GitHub.new_forge(
            "houseabsolute/ubi".to_string(),
            None,
            Some(server.url()),
            None,
        )?;

        let client = Client::new();
        let got_assets = forge.fetch_assets_released_by(&client, min_date, 7).await?;
        assert_eq!(got_assets.assets, vec![at_cutoff]);

        m.assert_async().await;

        Ok(())
    }

    #[cfg(feature = "attestations")]
    #[test]
    fn is_github_dot_com() -> Result<()> {
        for (forge_type, api_base, expect) in [
            (ForgeType::GitHub, None, true),
            // GitHub Enterprise Server
            (
                ForgeType::GitHub,
                Some("https://github.example.com/api/v3"),
                false,
            ),
            // GitHub Enterprise Cloud with data residency
            (
                ForgeType::GitHub,
                Some("https://api.example.ghe.com"),
                false,
            ),
            (ForgeType::GitLab, None, false),
            (ForgeType::Forgejo, None, false),
        ] {
            let what = format!("{forge_type:?} with {api_base:?}");
            let forge = forge_type.new_forge(
                "some/project".to_string(),
                None,
                api_base.map(String::from),
                None,
            )?;
            assert_eq!(forge.is_github_dot_com(), expect, "{what}");
        }
        Ok(())
    }

    #[cfg(feature = "attestations")]
    #[test]
    fn is_gitlab_dot_com() -> Result<()> {
        for (forge_type, api_base, expect) in [
            (ForgeType::GitLab, None, true),
            (
                ForgeType::GitLab,
                Some("https://gitlab.example.com/api/v4"),
                false,
            ),
            (ForgeType::GitHub, None, false),
            (ForgeType::Forgejo, None, false),
        ] {
            let what = format!("{forge_type:?} with {api_base:?}");
            let forge = forge_type.new_forge(
                "some/project".to_string(),
                None,
                api_base.map(String::from),
                None,
            )?;
            assert_eq!(forge.is_gitlab_dot_com(), expect, "{what}");
        }
        Ok(())
    }

    #[test]
    fn release_assets_has_the_tag_and_the_immutable_flag() -> Result<()> {
        let release: Release = serde_json::from_value(serde_json::json!({
            "tag_name": "v1.2.3",
            "immutable": true,
            "assets": [],
            "published_at": "2024-01-01T00:00:00Z",
        }))?;
        assert_eq!(
            ReleaseAssets::from(release),
            ReleaseAssets {
                tag: Some("v1.2.3".to_string()),
                immutable: true,
                assets: vec![],
            },
        );

        // Only GitHub sends `immutable`.
        let release: Release = serde_json::from_value(serde_json::json!({
            "tag_name": "v1.2.3",
            "assets": { "links": [] },
            "released_at": "2024-01-01T00:00:00Z",
        }))?;
        assert!(!ReleaseAssets::from(release).immutable);

        Ok(())
    }

    #[test]
    fn github_api_base_url() -> Result<()> {
        let url = ForgeType::GitHub.release_info_url(
            "houseabsolute/ubi",
            Url::parse("https://github.example.com/api/v4")?,
            None,
        );
        assert_eq!(
            url.as_str(),
            "https://github.example.com/api/v4/repos/houseabsolute/ubi/releases/latest"
        );
        Ok(())
    }

    #[test(tokio::test)]
    #[serial]
    async fn gitlab_fetch_assets_without_token() -> Result<()> {
        gitlab_fetch_assets(None, None).await
    }

    #[test(tokio::test)]
    #[serial]
    async fn gitlab_fetch_assets_with_token() -> Result<()> {
        gitlab_fetch_assets(None, Some("glpat-fakeToken")).await
    }

    #[test(tokio::test)]
    #[serial]
    async fn gitlab_fetch_assets_with_tag() -> Result<()> {
        gitlab_fetch_assets(Some("v1.0.0"), None).await
    }

    async fn gitlab_fetch_assets(tag: Option<&str>, token: Option<&str>) -> Result<()> {
        let _env = EnvGuard::new();
        env::remove_var("GITLAB_TOKEN");
        env::remove_var("CI_JOB_TOKEN");
        env::remove_var("CODEBERG_TOKEN");
        env::remove_var("FORGEJO_TOKEN");

        let assets = vec![Asset {
            name: "asset1".to_string(),
            url: Url::parse("https://gitlab.com/api/v4/projects/owner%2Frepo/releases/assets/1")?,
        }];

        let expect_path = if let Some(tag) = tag {
            format!("/projects/houseabsolute%2Fubi/releases/{tag}")
        } else {
            "/projects/houseabsolute%2Fubi/releases/permalink/latest".to_string()
        };
        let authorization_header_matcher = {
            if let Some(token) = token {
                mockito::Matcher::Exact(format!("Bearer {token}"))
            } else {
                mockito::Matcher::Missing
            }
        };
        let mut server = Server::new_async().await;
        let m = server
            .mock("GET", expect_path.as_str())
            .match_header("Authorization", authorization_header_matcher)
            .with_status(200)
            .with_body(serde_json::to_string(&gitlab::Release {
                assets: gitlab::Assets {
                    links: assets.clone(),
                },
                released_at: jiff::Timestamp::now(),
            })?)
            .create_async()
            .await;

        let forge = ForgeType::GitLab.new_forge(
            "houseabsolute/ubi".to_string(),
            tag.map(String::from),
            Some(server.url()),
            token.map(String::from),
        )?;

        let client = Client::new();
        let got_assets = forge.fetch_assets(&client).await?;
        assert_eq!(got_assets.assets, assets);

        m.assert_async().await;

        Ok(())
    }

    #[test]
    fn gitlab_api_base_url() -> Result<()> {
        let url = ForgeType::GitLab.release_info_url(
            "houseabsolute/ubi",
            Url::parse("https://gitlab.example.com/api/v4")?,
            None,
        );
        assert_eq!(
            url.as_str(),
            "https://gitlab.example.com/api/v4/projects/houseabsolute%2Fubi/releases/permalink/latest"
        );
        Ok(())
    }
}
