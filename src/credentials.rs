//! Finds the credential Claude Code should use, without making the user dig
//! out a token. Order: an API key in the environment, an explicit login token
//! in the environment, an API key in the tool's config file, and last the
//! user's existing Claude login (only with their consent). Only the
//! short-lived access token of that login is ever read: never the renewal
//! token, and the login file is never copied or changed.

use std::path::{Path, PathBuf};

pub const API_KEY_VARIABLE: &str = "ANTHROPIC_API_KEY";
pub const OAUTH_TOKEN_VARIABLE: &str = "CLAUDE_CODE_OAUTH_TOKEN";
/// A login with less time left than this is refused: a run could outlast it.
pub const MIN_LOGIN_VALIDITY_MS: u64 = 20 * 60 * 1000;
const MAX_SECRET_LEN: usize = 4096;
const MAX_FILE_BYTES: u64 = 256 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    ApiKey,
    OAuthToken,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Origin {
    Environment,
    ConfigFile,
    /// The user's existing Claude login. `None` when its expiry is unknown.
    ClaudeLogin {
        minutes_left: Option<u64>,
    },
    /// A long-lived token created for this run with `claude setup-token`.
    LongLived,
}

/// How the user's Claude login may be used for a run.
#[derive(Debug, Clone, Copy, PartialEq, Eq, clap::ValueEnum)]
pub enum LoginUse {
    /// The login's short-lived token, for runs that finish before it expires.
    Short,
    /// A new long-lived token from `claude setup-token`, kept in memory only.
    Long,
}

/// What the user picked at the prompt.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Choice {
    No,
    Short,
    Long,
}

/// What the prompt can offer about the short-lived token.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ShortOffer {
    Available { minutes_left: Option<u64> },
    TooLittleTimeLeft { minutes_left: u64 },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Offer {
    pub short: ShortOffer,
}

/// Whether, and how, the login may be used.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    /// Decided in advance with `--claude-login`.
    Chosen(LoginUse),
    /// A person is at a terminal: ask.
    Ask,
    /// Nobody to ask and no flag: do not use it.
    Refused,
}

/// One secret, what kind it is and where it came from.
#[derive(Clone, PartialEq, Eq)]
pub struct Credential {
    kind: Kind,
    secret: String,
    origin: Origin,
}

impl std::fmt::Debug for Credential {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Credential")
            .field("kind", &self.kind)
            .field("secret", &"<redacted>")
            .field("origin", &self.origin)
            .finish()
    }
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum CredentialError {
    #[error(
        "no Claude credential was found. Any one of these works:\n  \
         - set ANTHROPIC_API_KEY (billed per token)\n  \
         - add `api_key = \"...\"` under [claude-code] in {config_path} (the file must be readable only by you: chmod 600)\n  \
         - sign in with `claude`, then run again: you will be asked before your login is used (or pass --claude-login short|long)\n  \
         - set CLAUDE_CODE_OAUTH_TOKEN to a token from `claude setup-token`"
    )]
    NoCredential { config_path: String },
    #[error(
        "the credential from {origin} is not usable: it must be one line of printable characters without spaces, at most 4096 long (its value is not shown)"
    )]
    Unusable { origin: &'static str },
    #[error("{path} must be a regular file readable only by you; run `chmod 600 {path}`")]
    ConfigInsecure { path: String },
    #[error("cannot use {path}: {reason}")]
    ConfigUnreadable { path: String, reason: &'static str },
    #[error("cannot read your Claude login at {path}: {reason}")]
    LoginUnreadable { path: String, reason: &'static str },
    #[error(
        "your Claude login's short-lived token has {minutes_left} minutes left and a run needs at least 20. Run `claude` once to refresh it, or use --claude-login long"
    )]
    LoginExpiring { minutes_left: u64 },
    #[error(
        "your Claude login could be used, but it needs your permission: choose at the prompt (needs a terminal) or pass --claude-login short or --claude-login long"
    )]
    ConsentRequired,
    #[error("you chose not to use your Claude login, so there is no credential to use")]
    ConsentDeclined,
    #[error("`claude setup-token` did not produce a token: {reason}")]
    MintFailed { reason: String },
}

impl Credential {
    fn new(kind: Kind, secret: &str, origin: Origin) -> Result<Self, CredentialError> {
        let secret = secret.trim();
        if secret.is_empty()
            || secret.len() > MAX_SECRET_LEN
            || !secret.bytes().all(|b| b.is_ascii_graphic())
        {
            return Err(CredentialError::Unusable {
                origin: origin_name(origin),
            });
        }
        Ok(Self {
            kind,
            secret: secret.to_owned(),
            origin,
        })
    }

    pub fn api_key(secret: &str, origin: Origin) -> Result<Self, CredentialError> {
        Self::new(Kind::ApiKey, secret, origin)
    }

    pub fn oauth_token(secret: &str, origin: Origin) -> Result<Self, CredentialError> {
        Self::new(Kind::OAuthToken, secret, origin)
    }

    pub fn kind(&self) -> Kind {
        self.kind
    }

    pub fn origin(&self) -> Origin {
        self.origin
    }

    pub fn secret(&self) -> &str {
        &self.secret
    }

    /// The one environment variable Claude Code reads this credential from.
    pub fn environment_variable(&self) -> &'static str {
        match self.kind {
            Kind::ApiKey => API_KEY_VARIABLE,
            Kind::OAuthToken => OAUTH_TOKEN_VARIABLE,
        }
    }

    /// A sentence for the user. Never contains the secret.
    pub fn describe(&self) -> String {
        match (self.kind, self.origin) {
            (Kind::ApiKey, Origin::ConfigFile) => {
                "an API key from your context-yield config file (billed per token)".to_owned()
            }
            (Kind::ApiKey, _) => format!(
                "an API key from the environment variable {API_KEY_VARIABLE} (billed per token)"
            ),
            (Kind::OAuthToken, Origin::ClaudeLogin { minutes_left }) => {
                format!(
                    "your Claude login (short-lived token, {})",
                    time_left(minutes_left)
                )
            }
            (Kind::OAuthToken, Origin::LongLived) => {
                "a long-lived token created with `claude setup-token`, kept in memory for this run only".to_owned()
            }
            (Kind::OAuthToken, _) => {
                format!("the login token from the environment variable {OAUTH_TOKEN_VARIABLE}")
            }
        }
    }
}

fn time_left(minutes_left: Option<u64>) -> String {
    match minutes_left {
        None => "time left unknown".to_owned(),
        Some(m) if m >= 60 => format!("{} h {} min left", m / 60, m % 60),
        Some(m) => format!("{m} min left"),
    }
}

fn origin_name(origin: Origin) -> &'static str {
    match origin {
        Origin::Environment => "the environment",
        Origin::ConfigFile => "the config file",
        Origin::ClaudeLogin { .. } => "your Claude login",
        Origin::LongLived => "`claude setup-token`",
    }
}

/// The short-lived access token of the user's Claude login.
#[derive(Clone, PartialEq, Eq)]
pub struct Login {
    pub access_token: String,
    pub expires_at_ms: Option<u64>,
}

impl std::fmt::Debug for Login {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Login")
            .field("access_token", &"<redacted>")
            .field("expires_at_ms", &self.expires_at_ms)
            .finish()
    }
}

/// Everything resolution needs from the outside, so tests need no real files.
pub trait Sources {
    fn env(&self, name: &str) -> Option<String>;
    fn config_api_key(&self) -> Result<Option<String>, CredentialError>;
    fn login(&self) -> Result<Option<Login>, CredentialError>;
    fn now_ms(&self) -> u64;
    fn config_path(&self) -> String;
}

/// Picks exactly one credential. `ask` is called at most once, only when the
/// Claude login would be used. `mint` creates a long-lived token and is called
/// only when the user chose a long run.
pub fn resolve(
    sources: &dyn Sources,
    mode: Mode,
    ask: &mut dyn FnMut(&Offer) -> Choice,
    mint: &mut dyn FnMut() -> Result<String, CredentialError>,
) -> Result<Credential, CredentialError> {
    let present = |name: &str| sources.env(name).filter(|value| !value.trim().is_empty());
    if let Some(key) = present(API_KEY_VARIABLE) {
        return Credential::api_key(&key, Origin::Environment);
    }
    if let Some(token) = present(OAUTH_TOKEN_VARIABLE) {
        return Credential::oauth_token(&token, Origin::Environment);
    }
    if let Some(key) = sources
        .config_api_key()?
        .filter(|value| !value.trim().is_empty())
    {
        return Credential::api_key(&key, Origin::ConfigFile);
    }
    let Some(login) = sources.login()? else {
        return Err(CredentialError::NoCredential {
            config_path: sources.config_path(),
        });
    };
    let now = sources.now_ms();
    let minutes_left = login
        .expires_at_ms
        .map(|expires| expires.saturating_sub(now) / 60_000);
    let short = match login.expires_at_ms {
        Some(expires) if expires < now.saturating_add(MIN_LOGIN_VALIDITY_MS) => {
            ShortOffer::TooLittleTimeLeft {
                minutes_left: expires.saturating_sub(now) / 60_000,
            }
        }
        _ => ShortOffer::Available { minutes_left },
    };
    let choice = match mode {
        Mode::Chosen(LoginUse::Short) => Choice::Short,
        Mode::Chosen(LoginUse::Long) => Choice::Long,
        Mode::Ask => ask(&Offer { short }),
        Mode::Refused => return Err(CredentialError::ConsentRequired),
    };
    match (choice, short) {
        (Choice::No, _) => Err(CredentialError::ConsentDeclined),
        (Choice::Short, ShortOffer::TooLittleTimeLeft { minutes_left }) => {
            Err(CredentialError::LoginExpiring { minutes_left })
        }
        (Choice::Short, ShortOffer::Available { minutes_left }) => {
            Credential::oauth_token(&login.access_token, Origin::ClaudeLogin { minutes_left })
        }
        (Choice::Long, _) => Credential::oauth_token(&mint()?, Origin::LongLived),
    }
}

/// A plain, private, ordinary file; nothing else is read.
fn private_file_text(
    path: &Path,
    fail: impl Fn(&'static str) -> CredentialError,
    insecure: impl Fn() -> CredentialError,
) -> Result<Option<String>, CredentialError> {
    use std::io::Read;
    let meta = match std::fs::symlink_metadata(path) {
        Ok(meta) => meta,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(_) => return Err(fail("it cannot be inspected")),
    };
    if meta.file_type().is_symlink() || !meta.is_file() {
        return Err(insecure());
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if meta.permissions().mode() & 0o077 != 0 {
            return Err(insecure());
        }
    }
    if meta.len() > MAX_FILE_BYTES {
        return Err(fail("it is too large"));
    }
    let mut text = String::new();
    std::fs::File::open(path)
        .and_then(|file| file.take(MAX_FILE_BYTES).read_to_string(&mut text))
        .map_err(|_| fail("it cannot be read as text"))?;
    Ok(Some(text))
}

/// Whether any chosen assistant needs a Claude credential.
pub fn needs_credential(assistants: &[crate::cli::AssistantSpec]) -> bool {
    assistants
        .iter()
        .any(|assistant| assistant.name == crate::assistant::claude_code::NAME)
}

/// The flag decides; otherwise ask if a person is at a terminal; otherwise refuse.
pub fn mode_for(flag: Option<LoginUse>, interactive: bool) -> Mode {
    match (flag, interactive) {
        (Some(flag), _) => Mode::Chosen(flag),
        (None, true) => Mode::Ask,
        (None, false) => Mode::Refused,
    }
}

/// Shows the three choices and reads one line. Anything unclear is No.
pub fn prompt_choice(
    offer: &Offer,
    input: &mut dyn std::io::BufRead,
    output: &mut dyn std::io::Write,
) -> Choice {
    let short = match offer.short {
        ShortOffer::Available { minutes_left: None } => "time left unknown".to_owned(),
        ShortOffer::Available {
            minutes_left: Some(minutes),
        } => format!("token valid {}", duration(minutes)),
        ShortOffer::TooLittleTimeLeft { minutes_left } => {
            format!("not available: {} left", duration(minutes_left))
        }
    };
    let shown = write!(
        output,
        "Use your Claude login for this run?\n  \
         1) No\n  \
         2) Short run ({short})\n  \
         3) Long run (creates a 1-year token with `claude setup-token`, kept in memory)\n\
         Choose [1]: "
    )
    .and_then(|()| output.flush());
    let mut line = String::new();
    if shown.is_err() || input.read_line(&mut line).is_err() {
        return Choice::No;
    }
    match line.trim().to_ascii_lowercase().as_str() {
        "2" | "s" | "short" => Choice::Short,
        "3" | "l" | "long" => Choice::Long,
        _ => Choice::No,
    }
}

fn duration(minutes: u64) -> String {
    if minutes >= 60 {
        format!("{} h {} min", minutes / 60, minutes % 60)
    } else {
        format!("{minutes} min")
    }
}

/// Removes terminal colour and cursor codes (`ESC [ ... letter`).
fn strip_escapes(line: &str) -> String {
    let mut out = String::with_capacity(line.len());
    let mut chars = line.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '\u{1b}' {
            if chars.peek() == Some(&'[') {
                chars.next();
                for next in chars.by_ref() {
                    if next.is_ascii_alphabetic() {
                        break;
                    }
                }
            }
            continue;
        }
        out.push(c);
    }
    out
}

/// A word that looks like a credential: Anthropic's `sk-ant-` prefix, or a
/// long run of token characters standing alone on its line.
fn token_like(word: &str, alone: bool) -> bool {
    let token_chars = |s: &str| {
        s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
    };
    (word.starts_with("sk-ant-") && word.len() >= 27 && token_chars(word))
        || (alone && word.len() >= 40 && token_chars(word))
}

/// Copies `claude setup-token` output to `echo` with anything token-like
/// masked, and returns the last token-like value it printed.
pub fn capture_token(
    output: &mut dyn std::io::BufRead,
    echo: &mut dyn std::io::Write,
) -> Option<String> {
    let mut found = None;
    let mut line = String::new();
    loop {
        line.clear();
        match output.read_line(&mut line) {
            Ok(0) | Err(_) => break,
            Ok(_) => {}
        }
        let plain = strip_escapes(&line);
        let words: Vec<&str> = plain.split_whitespace().collect();
        let mut shown = line.clone();
        for word in &words {
            if token_like(word, words.len() == 1) {
                shown = shown.replace(word, "[token hidden]");
                found = Some((*word).to_owned());
            }
        }
        let _ = echo.write_all(shown.as_bytes());
    }
    let _ = echo.flush();
    found
}

/// Runs the user's own `claude setup-token` (browser approval) and returns the
/// token it prints. The token is never saved.
pub fn mint_with_setup_token() -> Result<String, CredentialError> {
    use std::process::{Command, Stdio};
    let failed = |reason: &str| CredentialError::MintFailed {
        reason: reason.to_owned(),
    };
    let mut child = Command::new("claude")
        .arg("setup-token")
        .stdin(Stdio::inherit())
        .stderr(Stdio::inherit())
        .stdout(Stdio::piped())
        .spawn()
        .map_err(|error| match error.kind() {
            std::io::ErrorKind::NotFound => failed("the `claude` command was not found"),
            _ => failed("it could not be started"),
        })?;
    let token = child.stdout.take().and_then(|stdout| {
        capture_token(&mut std::io::BufReader::new(stdout), &mut std::io::stderr())
    });
    let status = child
        .wait()
        .map_err(|_| failed("it could not be waited for"))?;
    if !status.success() {
        return Err(failed(&match status.code() {
            Some(code) => format!("it exited with status {code}"),
            None => "it was stopped".to_owned(),
        }));
    }
    token.ok_or_else(|| failed("no token was printed"))
}

/// Reads `[claude-code] api_key` from the tool's config file.
pub fn load_config_api_key(path: &Path) -> Result<Option<String>, CredentialError> {
    let shown = path.display().to_string();
    let unreadable = |reason| CredentialError::ConfigUnreadable {
        path: shown.clone(),
        reason,
    };
    let insecure = || CredentialError::ConfigInsecure {
        path: shown.clone(),
    };
    let Some(text) = private_file_text(path, unreadable, insecure)? else {
        return Ok(None);
    };
    let table: toml::Table =
        toml::from_str(&text).map_err(|_| unreadable("it is not valid TOML"))?;
    match table.get("claude-code") {
        None => Ok(None),
        Some(toml::Value::Table(section)) => match section.get("api_key") {
            None => Ok(None),
            Some(toml::Value::String(key)) => Ok(Some(key.clone())),
            Some(_) => Err(unreadable("api_key must be text")),
        },
        Some(_) => Err(unreadable("[claude-code] must be a table")),
    }
}

/// Reads only the access token and expiry of a Claude login file. The
/// renewal token in the same file is never copied out.
pub fn load_login(path: &Path) -> Result<Option<Login>, CredentialError> {
    let shown = path.display().to_string();
    let unreadable = |reason| CredentialError::LoginUnreadable {
        path: shown.clone(),
        reason,
    };
    let Some(text) = private_file_text(path, unreadable, || {
        unreadable("it is not a plain private file")
    })?
    else {
        return Ok(None);
    };
    let parsed: serde_json::Value =
        serde_json::from_str(&text).map_err(|_| unreadable("it is not valid JSON"))?;
    drop(text);
    let Some(oauth) = parsed.get("claudeAiOauth") else {
        return Ok(None);
    };
    let Some(serde_json::Value::String(token)) = oauth.get("accessToken") else {
        return Err(unreadable("its login has no usable access token"));
    };
    // Some versions store seconds, others milliseconds.
    let expires_at_ms = oauth
        .get("expiresAt")
        .and_then(serde_json::Value::as_u64)
        .map(|value| {
            if value < 100_000_000_000 {
                value * 1000
            } else {
                value
            }
        });
    Ok(Some(Login {
        access_token: token.clone(),
        expires_at_ms,
    }))
}

/// The real environment and files.
pub struct SystemSources {
    config_file: Option<PathBuf>,
    login_file: Option<PathBuf>,
}

impl SystemSources {
    pub fn from_environment() -> Self {
        let non_empty = |name: &str| std::env::var_os(name).filter(|value| !value.is_empty());
        let home = non_empty("HOME").map(PathBuf::from);
        let config_file = non_empty("XDG_CONFIG_HOME")
            .map(PathBuf::from)
            .filter(|dir| dir.is_absolute())
            .or_else(|| home.as_ref().map(|home| home.join(".config")))
            .map(|dir| dir.join("context-yield").join("config.toml"));
        let login_file = non_empty("CLAUDE_CONFIG_DIR")
            .map(PathBuf::from)
            .or_else(|| home.as_ref().map(|home| home.join(".claude")))
            .map(|dir| dir.join(".credentials.json"));
        Self {
            config_file,
            login_file,
        }
    }
}

impl Sources for SystemSources {
    fn env(&self, name: &str) -> Option<String> {
        std::env::var(name).ok()
    }
    fn config_api_key(&self) -> Result<Option<String>, CredentialError> {
        match &self.config_file {
            Some(path) => load_config_api_key(path),
            None => Ok(None),
        }
    }
    fn login(&self) -> Result<Option<Login>, CredentialError> {
        match &self.login_file {
            Some(path) => load_login(path),
            None => Ok(None),
        }
    }
    fn now_ms(&self) -> u64 {
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |elapsed| {
                u64::try_from(elapsed.as_millis()).unwrap_or(u64::MAX)
            })
    }
    fn config_path(&self) -> String {
        self.config_file.as_ref().map_or_else(
            || "~/.config/context-yield/config.toml".to_owned(),
            |path| path.display().to_string(),
        )
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;

    use super::*;

    const KEY: &str = "sk-ant-test-KEYSENTINEL-1234";
    const TOKEN: &str = "tok-test-TOKENSENTINEL-5678";
    const ACCESS: &str = "acc-test-ACCESSSENTINEL-9012";
    const NOW: u64 = 1_800_000_000_000;
    const HOUR: u64 = 60 * 60 * 1000;

    struct Fake {
        env: HashMap<&'static str, String>,
        config: Result<Option<String>, CredentialError>,
        login: Result<Option<Login>, CredentialError>,
    }

    impl Fake {
        fn empty() -> Self {
            Self {
                env: HashMap::new(),
                config: Ok(None),
                login: Ok(None),
            }
        }
        fn with_login(expires_in: Option<u64>) -> Self {
            Self {
                login: Ok(Some(Login {
                    access_token: ACCESS.to_owned(),
                    expires_at_ms: expires_in.map(|ms| NOW + ms),
                })),
                ..Self::empty()
            }
        }
    }

    impl Sources for Fake {
        fn env(&self, name: &str) -> Option<String> {
            self.env.get(name).cloned()
        }
        fn config_api_key(&self) -> Result<Option<String>, CredentialError> {
            self.config.clone()
        }
        fn login(&self) -> Result<Option<Login>, CredentialError> {
            self.login.clone()
        }
        fn now_ms(&self) -> u64 {
            NOW
        }
        fn config_path(&self) -> String {
            "/home/u/.config/context-yield/config.toml".to_owned()
        }
    }

    const LONG: &str = "sk-ant-oat01-LONGSENTINEL-0123456789abcdefghij";
    const SHORT: Mode = Mode::Chosen(LoginUse::Short);

    fn never_ask(_: &Offer) -> Choice {
        panic!("the user must not be asked here")
    }

    fn never_mint() -> Result<String, CredentialError> {
        panic!("no long-lived token may be created here")
    }

    fn pick(fake: &Fake, mode: Mode) -> Result<Credential, CredentialError> {
        resolve(fake, mode, &mut never_ask, &mut never_mint)
    }

    fn offer(minutes_left: Option<u64>) -> Offer {
        Offer {
            short: ShortOffer::Available { minutes_left },
        }
    }

    #[test]
    fn an_api_key_in_the_environment_wins_over_everything() {
        let mut fake = Fake::with_login(Some(5 * HOUR));
        fake.env.insert(API_KEY_VARIABLE, KEY.to_owned());
        fake.env.insert(OAUTH_TOKEN_VARIABLE, TOKEN.to_owned());
        fake.config = Ok(Some("sk-ant-from-config".to_owned()));
        let credential = pick(&fake, Mode::Refused).unwrap();
        assert_eq!(credential.kind(), Kind::ApiKey);
        assert_eq!(credential.secret(), KEY);
        assert_eq!(credential.origin(), Origin::Environment);
        assert_eq!(credential.environment_variable(), "ANTHROPIC_API_KEY");
    }

    #[test]
    fn an_explicit_login_token_in_the_environment_beats_the_config_file_and_the_login() {
        let mut fake = Fake::with_login(Some(5 * HOUR));
        fake.env.insert(OAUTH_TOKEN_VARIABLE, TOKEN.to_owned());
        fake.config = Ok(Some(KEY.to_owned()));
        let credential = pick(&fake, Mode::Refused).unwrap();
        assert_eq!(credential.kind(), Kind::OAuthToken);
        assert_eq!(credential.secret(), TOKEN);
        assert_eq!(credential.environment_variable(), "CLAUDE_CODE_OAUTH_TOKEN");
    }

    #[test]
    fn the_config_file_key_is_used_when_the_environment_has_none() {
        let mut fake = Fake::with_login(Some(5 * HOUR));
        fake.config = Ok(Some(KEY.to_owned()));
        let credential = pick(&fake, Mode::Refused).unwrap();
        assert_eq!(credential.kind(), Kind::ApiKey);
        assert_eq!(credential.origin(), Origin::ConfigFile);
    }

    #[test]
    fn the_login_is_used_with_consent_and_only_its_access_token() {
        let fake = Fake::with_login(Some(3 * HOUR));
        let credential = pick(&fake, SHORT).unwrap();
        assert_eq!(credential.kind(), Kind::OAuthToken);
        assert_eq!(credential.secret(), ACCESS);
        assert_eq!(
            credential.origin(),
            Origin::ClaudeLogin {
                minutes_left: Some(180)
            }
        );
        assert_eq!(credential.environment_variable(), "CLAUDE_CODE_OAUTH_TOKEN");
    }

    #[test]
    fn the_user_is_asked_once_with_the_time_left_and_each_choice_does_what_it_says() {
        let fake = Fake::with_login(Some(3 * HOUR));
        let mut offers = Vec::new();
        let short = resolve(
            &fake,
            Mode::Ask,
            &mut |o| {
                offers.push(*o);
                Choice::Short
            },
            &mut never_mint,
        )
        .unwrap();
        assert_eq!(short.secret(), ACCESS);
        assert_eq!(offers, [offer(Some(180))]);

        let mut minted = 0;
        let long = resolve(&fake, Mode::Ask, &mut |_| Choice::Long, &mut || {
            minted += 1;
            Ok(LONG.to_owned())
        })
        .unwrap();
        assert_eq!(minted, 1);
        assert_eq!(long.secret(), LONG);
        assert_eq!(long.kind(), Kind::OAuthToken);
        assert_eq!(long.origin(), Origin::LongLived);
        assert_eq!(long.environment_variable(), "CLAUDE_CODE_OAUTH_TOKEN");

        let mut calls = 0;
        let declined = resolve(
            &fake,
            Mode::Ask,
            &mut |_| {
                calls += 1;
                Choice::No
            },
            &mut never_mint,
        );
        assert_eq!(declined.unwrap_err(), CredentialError::ConsentDeclined);
        assert_eq!(calls, 1);
    }

    #[test]
    fn the_flag_chooses_without_asking() {
        let fake = Fake::with_login(Some(3 * HOUR));
        assert_eq!(pick(&fake, SHORT).unwrap().secret(), ACCESS);
        let long = resolve(
            &fake,
            Mode::Chosen(LoginUse::Long),
            &mut never_ask,
            &mut || Ok(LONG.to_owned()),
        )
        .unwrap();
        assert_eq!(long.origin(), Origin::LongLived);
    }

    #[test]
    fn a_long_run_that_produces_no_token_is_an_error() {
        let fake = Fake::with_login(Some(3 * HOUR));
        let failure = CredentialError::MintFailed {
            reason: "it exited with status 1".to_owned(),
        };
        let error = resolve(
            &fake,
            Mode::Chosen(LoginUse::Long),
            &mut never_ask,
            &mut || Err(failure.clone()),
        )
        .unwrap_err();
        assert_eq!(error, failure);
        let unusable = resolve(
            &fake,
            Mode::Chosen(LoginUse::Long),
            &mut never_ask,
            &mut || Ok("has space".to_owned()),
        )
        .unwrap_err();
        assert!(
            matches!(unusable, CredentialError::Unusable { .. }),
            "{unusable:?}"
        );
    }

    #[test]
    fn without_a_flag_or_a_terminal_the_login_is_refused_and_nobody_is_asked() {
        let fake = Fake::with_login(Some(3 * HOUR));
        let error = pick(&fake, Mode::Refused).unwrap_err();
        assert_eq!(error, CredentialError::ConsentRequired);
        assert!(
            error.to_string().contains("--claude-login short"),
            "{error}"
        );
        assert!(error.to_string().contains("--claude-login long"), "{error}");
    }

    #[test]
    fn a_short_token_about_to_expire_rules_out_a_short_run_but_not_a_long_one() {
        for left_minutes in [0, 10, 19] {
            let fake = Fake::with_login(Some(left_minutes * 60 * 1000));
            let error = pick(&fake, SHORT).unwrap_err();
            assert_eq!(
                error,
                CredentialError::LoginExpiring {
                    minutes_left: left_minutes
                }
            );
            assert!(error.to_string().contains("--claude-login long"), "{error}");

            let mut offers = Vec::new();
            let refused = resolve(
                &fake,
                Mode::Ask,
                &mut |o| {
                    offers.push(*o);
                    Choice::Short
                },
                &mut never_mint,
            );
            assert!(matches!(
                refused,
                Err(CredentialError::LoginExpiring { .. })
            ));
            assert_eq!(
                offers[0].short,
                ShortOffer::TooLittleTimeLeft {
                    minutes_left: left_minutes
                }
            );
            let long = resolve(&fake, Mode::Ask, &mut |_| Choice::Long, &mut || {
                Ok(LONG.to_owned())
            });
            assert_eq!(long.unwrap().origin(), Origin::LongLived);
        }
        let expired = Fake {
            login: Ok(Some(Login {
                access_token: ACCESS.to_owned(),
                expires_at_ms: Some(NOW - HOUR),
            })),
            ..Fake::empty()
        };
        assert_eq!(
            pick(&expired, SHORT).unwrap_err(),
            CredentialError::LoginExpiring { minutes_left: 0 }
        );
        assert!(pick(&Fake::with_login(Some(25 * 60 * 1000)), SHORT).is_ok());
    }

    #[test]
    fn a_login_with_an_unknown_expiry_is_allowed_and_says_so() {
        let credential = pick(&Fake::with_login(None), SHORT).unwrap();
        assert_eq!(
            credential.origin(),
            Origin::ClaudeLogin { minutes_left: None }
        );
        assert!(
            credential.describe().contains("unknown"),
            "{}",
            credential.describe()
        );
    }

    #[test]
    fn nothing_found_lists_every_way_to_fix_it_and_the_config_path() {
        let error = pick(&Fake::empty(), Mode::Ask).unwrap_err();
        let text = error.to_string();
        for part in [
            "ANTHROPIC_API_KEY",
            "/home/u/.config/context-yield/config.toml",
            "chmod 600",
            "--claude-login",
            "claude setup-token",
        ] {
            assert!(text.contains(part), "{part} missing: {text}");
        }
    }

    #[test]
    fn unusable_secrets_are_refused_and_never_echoed() {
        for bad in ["has space", "line\nbreak", "tab\there", &"x".repeat(4097)] {
            for variable in [API_KEY_VARIABLE, OAUTH_TOKEN_VARIABLE] {
                let mut fake = Fake::empty();
                fake.env.insert(variable, bad.to_owned());
                let error = pick(&fake, Mode::Refused).unwrap_err();
                assert!(
                    matches!(error, CredentialError::Unusable { .. }),
                    "{error:?}"
                );
                assert!(!error.to_string().contains(bad), "the value leaked");
            }
        }
        // Blank values count as unset, so the next source is tried.
        let mut fake = Fake::with_login(Some(3 * HOUR));
        fake.env.insert(API_KEY_VARIABLE, "   ".to_owned());
        assert_eq!(
            pick(&fake, SHORT).unwrap().origin(),
            Origin::ClaudeLogin {
                minutes_left: Some(180)
            }
        );
    }

    #[test]
    fn a_broken_config_file_is_an_error_not_a_silent_fallback_to_the_login() {
        let mut fake = Fake::with_login(Some(3 * HOUR));
        fake.config = Err(CredentialError::ConfigInsecure {
            path: "/home/u/.config/context-yield/config.toml".to_owned(),
        });
        let error = pick(&fake, SHORT).unwrap_err();
        assert!(
            matches!(error, CredentialError::ConfigInsecure { .. }),
            "{error:?}"
        );
    }

    #[test]
    fn debug_output_and_descriptions_never_show_a_secret() {
        let credentials = [
            Credential::api_key(KEY, Origin::Environment).unwrap(),
            Credential::oauth_token(TOKEN, Origin::Environment).unwrap(),
            Credential::oauth_token(
                ACCESS,
                Origin::ClaudeLogin {
                    minutes_left: Some(90),
                },
            )
            .unwrap(),
            Credential::oauth_token(LONG, Origin::LongLived).unwrap(),
        ];
        for credential in &credentials {
            let shown = format!("{credential:?} {:#?} {}", credential, credential.describe());
            for secret in [KEY, TOKEN, ACCESS, LONG] {
                assert!(!shown.contains(secret), "{shown}");
            }
            assert!(!credential.describe().is_empty());
        }
        let login = Login {
            access_token: ACCESS.to_owned(),
            expires_at_ms: Some(1),
        };
        assert!(!format!("{login:?}").contains(ACCESS));
    }

    #[test]
    fn descriptions_tell_the_user_what_will_be_used_and_whether_it_bills() {
        let api = Credential::api_key(KEY, Origin::ConfigFile)
            .unwrap()
            .describe();
        assert!(
            api.contains("API key") && api.contains("config file") && api.contains("billed"),
            "{api}"
        );
        let login = Credential::oauth_token(
            ACCESS,
            Origin::ClaudeLogin {
                minutes_left: Some(125),
            },
        )
        .unwrap()
        .describe();
        assert!(
            login.contains("Claude login") && login.contains("2 h 5 min"),
            "{login}"
        );
        let long = Credential::oauth_token(LONG, Origin::LongLived)
            .unwrap()
            .describe();
        assert!(
            long.contains("claude setup-token") && long.contains("memory"),
            "{long}"
        );
    }

    #[test]
    fn only_claude_code_needs_a_credential() {
        let specs = |names: &[&str]| -> Vec<crate::cli::AssistantSpec> {
            names.iter().map(|n| n.parse().unwrap()).collect()
        };
        assert!(!needs_credential(&specs(&["mock"])));
        assert!(needs_credential(&specs(&["claude-code"])));
        assert!(needs_credential(&specs(&[
            "mock",
            "claude-code=some-model"
        ])));
        assert!(!needs_credential(&[]));
    }

    #[test]
    fn the_flag_decides_first_then_whether_someone_can_be_asked() {
        for flag in [LoginUse::Short, LoginUse::Long] {
            assert_eq!(mode_for(Some(flag), true), Mode::Chosen(flag));
            assert_eq!(mode_for(Some(flag), false), Mode::Chosen(flag));
        }
        assert_eq!(mode_for(None, true), Mode::Ask);
        assert_eq!(mode_for(None, false), Mode::Refused);
    }

    #[test]
    fn the_prompt_lists_three_short_choices_and_defaults_to_no() {
        let mut shown = Vec::new();
        prompt_choice(&offer(Some(289)), &mut "\n".as_bytes(), &mut shown);
        let shown = String::from_utf8(shown).unwrap();
        assert_eq!(
            shown,
            "Use your Claude login for this run?\n  \
             1) No\n  \
             2) Short run (token valid 4 h 49 min)\n  \
             3) Long run (creates a 1-year token with `claude setup-token`, kept in memory)\n\
             Choose [1]: "
        );
        for (answer, want) in [
            ("\n", Choice::No),
            ("1\n", Choice::No),
            ("n\n", Choice::No),
            ("no\n", Choice::No),
            ("", Choice::No),
            ("maybe\n", Choice::No),
            ("4\n", Choice::No),
            ("2\n", Choice::Short),
            (" short \n", Choice::Short),
            ("3\n", Choice::Long),
            ("LONG\n", Choice::Long),
        ] {
            let got = prompt_choice(&offer(Some(289)), &mut answer.as_bytes(), &mut Vec::new());
            assert_eq!(got, want, "{answer:?}");
        }
    }

    #[test]
    fn the_prompt_says_when_a_short_run_is_not_possible() {
        let mut shown = Vec::new();
        let tight = Offer {
            short: ShortOffer::TooLittleTimeLeft { minutes_left: 7 },
        };
        prompt_choice(&tight, &mut "\n".as_bytes(), &mut shown);
        let shown = String::from_utf8(shown).unwrap();
        assert!(
            shown.contains("2) Short run (not available: 7 min left)"),
            "{shown}"
        );
        let mut unknown = Vec::new();
        prompt_choice(&offer(None), &mut "\n".as_bytes(), &mut unknown);
        assert!(
            String::from_utf8(unknown)
                .unwrap()
                .contains("2) Short run (time left unknown)")
        );
    }

    #[test]
    fn the_long_lived_token_is_captured_and_masked_in_what_the_user_sees() {
        let output = format!(
            "\x1b[1mOpening browser...\x1b[0m\nYour OAuth token (valid for 1 year):\n\n\x1b[32m{LONG}\x1b[0m\n\nStore it securely.\n"
        );
        let mut echoed = Vec::new();
        let token = capture_token(&mut output.as_bytes(), &mut echoed);
        assert_eq!(token.as_deref(), Some(LONG));
        let echoed = String::from_utf8(echoed).unwrap();
        assert!(!echoed.contains(LONG), "{echoed}");
        assert!(!echoed.contains("LONGSENTINEL"), "{echoed}");
        assert!(echoed.contains("Opening browser"), "{echoed}");
        assert!(echoed.contains("[token hidden]"), "{echoed}");
    }

    #[test]
    fn capture_takes_the_last_token_and_ignores_ordinary_lines() {
        let two = format!("sk-ant-oat01-FIRSTSENTINEL-aaaaaaaaaaaaaaaaaaaaaa\nnoise\n{LONG}\n");
        assert_eq!(
            capture_token(&mut two.as_bytes(), &mut Vec::new()).as_deref(),
            Some(LONG)
        );
        let none = "Authorization cancelled.\nhttps://claude.ai/oauth/authorize?code=true\n";
        assert_eq!(capture_token(&mut none.as_bytes(), &mut Vec::new()), None);
        let prefixed = format!("Token: {LONG}\n");
        assert_eq!(
            capture_token(&mut prefixed.as_bytes(), &mut Vec::new()).as_deref(),
            Some(LONG)
        );
    }

    // ---- the two file readers, with synthetic files in a temp folder ----

    #[cfg(unix)]
    fn write_mode(dir: &Path, name: &str, text: &str, mode: u32) -> PathBuf {
        use std::os::unix::fs::PermissionsExt;
        let path = dir.join(name);
        std::fs::write(&path, text).unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(mode)).unwrap();
        path
    }

    #[cfg(unix)]
    #[test]
    fn the_config_file_must_be_private_and_is_read_for_one_key_only() {
        let dir = tempfile::tempdir().unwrap();
        let missing = dir.path().join("none.toml");
        assert_eq!(load_config_api_key(&missing), Ok(None));

        let good = write_mode(
            dir.path(),
            "good.toml",
            &format!("[other]\nx = 1\n\n[claude-code]\napi_key = \"{KEY}\"\n"),
            0o600,
        );
        assert_eq!(load_config_api_key(&good), Ok(Some(KEY.to_owned())));

        let loose = write_mode(
            dir.path(),
            "loose.toml",
            "[claude-code]\napi_key = \"k\"\n",
            0o644,
        );
        assert!(matches!(
            load_config_api_key(&loose),
            Err(CredentialError::ConfigInsecure { .. })
        ));

        let link = dir.path().join("link.toml");
        std::os::unix::fs::symlink(&good, &link).unwrap();
        assert!(matches!(
            load_config_api_key(&link),
            Err(CredentialError::ConfigInsecure { .. })
        ));

        let no_table = write_mode(dir.path(), "no.toml", "[other]\nx = 1\n", 0o600);
        assert_eq!(load_config_api_key(&no_table), Ok(None));
    }

    #[cfg(unix)]
    #[test]
    fn a_malformed_or_oversized_config_file_is_refused_without_quoting_its_content() {
        let dir = tempfile::tempdir().unwrap();
        let broken = write_mode(
            dir.path(),
            "broken.toml",
            &format!("api_key = {KEY} = ="),
            0o600,
        );
        let error = load_config_api_key(&broken).unwrap_err();
        assert!(
            matches!(error, CredentialError::ConfigUnreadable { .. }),
            "{error:?}"
        );
        assert!(!error.to_string().contains(KEY), "{error}");

        let wrong_type = write_mode(
            dir.path(),
            "type.toml",
            "[claude-code]\napi_key = 5\n",
            0o600,
        );
        assert!(matches!(
            load_config_api_key(&wrong_type),
            Err(CredentialError::ConfigUnreadable { .. })
        ));

        let huge = write_mode(dir.path(), "huge.toml", &"#".repeat(300 * 1024), 0o600);
        assert!(matches!(
            load_config_api_key(&huge),
            Err(CredentialError::ConfigUnreadable { .. })
        ));
    }

    #[cfg(unix)]
    #[test]
    fn the_login_reader_returns_only_the_access_token_and_expiry() {
        let dir = tempfile::tempdir().unwrap();
        let file = write_mode(
            dir.path(),
            ".credentials.json",
            &format!(
                r#"{{"claudeAiOauth":{{"accessToken":"{ACCESS}","refreshToken":"REFRESHSENTINEL","expiresAt":{},"scopes":["a"],"subscriptionType":"max"}}}}"#,
                NOW + HOUR
            ),
            0o600,
        );
        let login = load_login(&file).unwrap().expect("a login");
        assert_eq!(login.access_token, ACCESS);
        assert_eq!(login.expires_at_ms, Some(NOW + HOUR));
        assert!(!format!("{login:?}").contains("REFRESHSENTINEL"));
        assert_eq!(load_login(&dir.path().join("absent.json")), Ok(None));

        let seconds = write_mode(
            dir.path(),
            "seconds.json",
            &format!(
                r#"{{"claudeAiOauth":{{"accessToken":"{ACCESS}","expiresAt":{}}}}}"#,
                (NOW + HOUR) / 1000
            ),
            0o600,
        );
        assert_eq!(
            load_login(&seconds).unwrap().unwrap().expires_at_ms,
            Some(NOW + HOUR)
        );

        let no_expiry = write_mode(
            dir.path(),
            "noexp.json",
            &format!(r#"{{"claudeAiOauth":{{"accessToken":"{ACCESS}"}}}}"#),
            0o600,
        );
        assert_eq!(load_login(&no_expiry).unwrap().unwrap().expires_at_ms, None);
    }

    #[cfg(unix)]
    #[test]
    fn an_unreadable_login_file_is_an_error_that_never_quotes_the_file() {
        let dir = tempfile::tempdir().unwrap();
        for (name, text) in [
            ("a.json", "not json REFRESHSENTINEL"),
            (
                "b.json",
                r#"{"claudeAiOauth":{"refreshToken":"REFRESHSENTINEL"}}"#,
            ),
            ("d.json", r#"{"claudeAiOauth":{"accessToken":5}}"#),
        ] {
            let file = write_mode(dir.path(), name, text, 0o600);
            let error = load_login(&file).unwrap_err();
            assert!(
                matches!(error, CredentialError::LoginUnreadable { .. }),
                "{name}: {error:?}"
            );
            assert!(!error.to_string().contains("REFRESHSENTINEL"), "{error}");
        }
        // A credentials file with no subscription login in it means "no login found".
        let other = write_mode(dir.path(), "c.json", r#"{"other":1}"#, 0o600);
        assert_eq!(load_login(&other), Ok(None));
        let target = write_mode(dir.path(), "t.json", "{}", 0o600);
        let link = dir.path().join("link.json");
        std::os::unix::fs::symlink(&target, &link).unwrap();
        assert!(matches!(
            load_login(&link),
            Err(CredentialError::LoginUnreadable { .. })
        ));
    }
}
