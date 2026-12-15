//! Privacy-safe sync diagnostics: counts, versions and sanitized error context.
use super::Sync;
use crate::{attachments, fs as workspace_fs, state::State};
use rune::{FileDialogOptions, Tx};
use serde::Serialize;
use std::{
    fs,
    io::{self, Write},
    path::Path,
};

pub const SCHEMA: &str = "munin-diagnostics/1";
pub const EXTENSION: &str = "json";
const MAX_DIAGNOSTIC_CHARS: usize = 500;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DiagnosticEntry {
    pub context: String,
    pub detail: String,
}

#[derive(Serialize)]
struct Report {
    schema: &'static str,
    app_version: &'static str,
    platform: PlatformInfo,
    workspace: WorkspaceInfo,
    sync: SyncInfo,
    errors: ErrorInfo,
}

#[derive(Serialize)]
struct PlatformInfo {
    os: &'static str,
    arch: &'static str,
}

#[derive(Serialize)]
struct WorkspaceInfo {
    open: bool,
    scan_ok: bool,
    notes: usize,
    images: usize,
}

#[derive(Serialize)]
struct SyncInfo {
    protocol: String,
    enabled: bool,
    ready: bool,
    pairing: bool,
    nearby: bool,
    invitation_pending: bool,
    paired_devices: usize,
    seen_devices: usize,
    nearby_devices: usize,
    pending_requests: usize,
    conflicts: usize,
    last_exchange_ago_secs: Option<u64>,
}

#[derive(Serialize)]
struct ErrorInfo {
    sync: Option<String>,
    file: Option<String>,
    peer_config: Option<String>,
    attachment: Option<String>,
    peers: Vec<String>,
    details: Vec<SanitizedDetail>,
}

#[derive(Serialize)]
struct SanitizedDetail {
    context: String,
    detail: String,
}

fn count_images(root: &Path) -> usize {
    let directory = root.join(attachments::DIR);
    let Ok(meta) = fs::symlink_metadata(&directory) else {
        return 0;
    };
    if !meta.is_dir() || meta.file_type().is_symlink() {
        return 0;
    }
    fs::read_dir(&directory)
        .map(|entries| {
            entries
                .filter_map(Result::ok)
                .filter(|entry| {
                    attachments::valid_key(&entry.file_name().to_string_lossy())
                        && entry.file_type().is_ok_and(|ty| ty.is_file())
                })
                .count()
        })
        .unwrap_or(0)
}

fn sensitive_values(s: &State) -> Vec<String> {
    let mut values = Vec::new();
    if let Some(root) = s.workspace.as_deref() {
        let display = root.display().to_string();
        if !display.is_empty() {
            values.push(display);
        }
        if let Ok(canonical) = root.canonicalize() {
            let value = canonical.display().to_string();
            if !value.is_empty() {
                values.push(value);
            }
        }
        let portable = crate::state::path_id(root);
        if !portable.is_empty() {
            values.push(portable);
        }
        if let Some(name) = root.file_name() {
            let name = name.to_string_lossy().into_owned();
            if name.len() >= 2 {
                values.push(name);
            }
        }
    }
    if let Some(device) = s.sync.device_id() {
        values.push(device);
    }
    if let Some((code, _)) = &s.sync.invitation {
        values.push(code.clone());
    }
    for peer in s.sync.peers() {
        if peer.name.len() >= 2 {
            values.push(peer.name.clone());
        }
        values.push(peer.addr.id.to_string());
    }
    for device in s.sync.nearby_devices.values() {
        if device.name.len() >= 2 {
            values.push(device.name.clone());
        }
        values.push(device.addr.id.to_string());
    }
    for request in s.sync.requests.values() {
        if request.peer.name.len() >= 2 {
            values.push(request.peer.name.clone());
        }
        values.push(request.peer.addr.id.to_string());
    }
    values.sort_by_key(|value| std::cmp::Reverse(value.len()));
    values.dedup();
    values
}

fn redact_prefixed(text: &str, prefix: &str, label: &str) -> String {
    let mut out = String::new();
    let mut rest = text;
    while let Some(position) = rest.find(prefix) {
        out.push_str(&rest[..position]);
        out.push_str(label);
        let after = &rest[position + prefix.len()..];
        let end = after
            .find(|ch: char| !(ch.is_ascii_alphanumeric() || ch == '-' || ch == '_'))
            .unwrap_or(after.len());
        rest = &after[end..];
    }
    out.push_str(rest);
    out
}

fn redact_url(text: &str, scheme: &str) -> String {
    let mut out = String::new();
    let mut rest = text;
    while let Some(position) = rest.find(scheme) {
        out.push_str(&rest[..position]);
        out.push_str("[url]");
        let after = &rest[position + scheme.len()..];
        let end = after
            .find(|ch: char| {
                ch.is_whitespace() || matches!(ch, ')' | ']' | '}' | '"' | '\'' | '<' | '>')
            })
            .unwrap_or(after.len());
        rest = &after[end..];
    }
    out.push_str(rest);
    out
}

fn is_address(core: &str) -> bool {
    let ipv4 = core.contains('.')
        && core.chars().all(|ch| ch.is_ascii_digit() || ch == '.')
        && core.chars().filter(|ch| *ch == '.').count() == 3;
    let colon = core.contains(':')
        && core
            .chars()
            .all(|ch| ch.is_ascii_hexdigit() || matches!(ch, ':' | '.'));
    ipv4 || colon
}

fn is_path(core: &str) -> bool {
    core.contains('/')
        || core.contains('\\')
        || core.ends_with(".md")
        || core.ends_with(".MD")
        || (core.len() >= 3
            && core.as_bytes()[0].is_ascii_alphabetic()
            && core.as_bytes()[1] == b':')
}

fn is_identifier(core: &str) -> bool {
    let hex = core.len() >= 16 && core.bytes().all(|byte| byte.is_ascii_hexdigit());
    let token = core.len() >= 24
        && core
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'-'));
    hex || token
}

fn sanitize_token(token: &str) -> String {
    let core = token.trim_matches(|ch: char| {
        matches!(
            ch,
            ',' | ';'
                | '('
                | ')'
                | '['
                | ']'
                | '{'
                | '}'
                | '\''
                | '"'
                | '`'
                | '<'
                | '>'
                | '.'
                | '!'
                | '?'
                | ':'
        )
    });
    if core.is_empty() {
        return token.to_owned();
    }
    let Some(position) = token.find(core) else {
        return token.to_owned();
    };
    let label = if is_path(core) {
        "[path]"
    } else if is_identifier(core) {
        "[id]"
    } else if is_address(core) {
        "[address]"
    } else {
        return token.to_owned();
    };
    let prefix = &token[..position];
    let suffix = &token[position + core.len()..];
    format!("{prefix}{label}{suffix}")
}

fn sanitize(input: &str, sensitive: &[String]) -> String {
    let mut text: String = input
        .chars()
        .map(|ch| if ch.is_control() { ' ' } else { ch })
        .collect();
    for value in sensitive {
        if !value.is_empty() {
            text = text.replace(value, "[redacted]");
        }
    }
    text = redact_prefixed(&text, "munin1-", "[invitation]");
    text = redact_url(&text, "https://");
    text = redact_url(&text, "http://");
    let mut result = text
        .split_whitespace()
        .map(sanitize_token)
        .collect::<Vec<_>>()
        .join(" ");
    if result.chars().count() > MAX_DIAGNOSTIC_CHARS {
        result = result.chars().take(MAX_DIAGNOSTIC_CHARS).collect();
        result.push('…');
    }
    result
}

fn sanitize_optional(value: Option<&String>, sensitive: &[String]) -> Option<String> {
    value
        .map(|value| sanitize(value, sensitive))
        .filter(|value| !value.is_empty())
}

pub fn generate(s: &State) -> io::Result<Vec<u8>> {
    let sensitive = sensitive_values(s);
    let (scan_ok, notes, images) = match s.workspace.as_deref() {
        Some(root) => match workspace_fs::scan_workspace(root) {
            Ok(files) => (true, files.len(), count_images(root)),
            Err(_) => (false, 0, count_images(root)),
        },
        None => (true, 0, 0),
    };
    let mut peer_errors: Vec<String> = s
        .sync
        .peer_errors
        .values()
        .map(|error| sanitize(error, &sensitive))
        .collect();
    peer_errors.sort();
    peer_errors.dedup();
    let details = s
        .sync
        .diagnostic_log
        .iter()
        .map(|entry| SanitizedDetail {
            context: entry.context.clone(),
            detail: sanitize(&entry.detail, &sensitive),
        })
        .collect();
    let report = Report {
        schema: SCHEMA,
        app_version: env!("CARGO_PKG_VERSION"),
        platform: PlatformInfo {
            os: std::env::consts::OS,
            arch: std::env::consts::ARCH,
        },
        workspace: WorkspaceInfo {
            open: s.workspace.is_some(),
            scan_ok,
            notes,
            images,
        },
        sync: SyncInfo {
            protocol: String::from_utf8_lossy(super::network::ALPN).into_owned(),
            enabled: s.sync.enabled(),
            ready: s.sync.ready,
            pairing: s.sync.pairing,
            nearby: s.sync.nearby,
            invitation_pending: s.sync.invitation.is_some(),
            paired_devices: s.sync.peers().len(),
            seen_devices: s.sync.last_seen.len(),
            nearby_devices: s.sync.nearby_devices.len(),
            pending_requests: s.sync.requests.len(),
            conflicts: s.sync.conflicts().len(),
            last_exchange_ago_secs: s.sync.last_success.map(|time| time.elapsed().as_secs()),
        },
        errors: ErrorInfo {
            sync: sanitize_optional(s.sync.error.as_ref(), &sensitive),
            file: sanitize_optional(s.sync.file_error.as_ref(), &sensitive),
            peer_config: sanitize_optional(s.sync.peer_config_error.as_ref(), &sensitive),
            attachment: sanitize_optional(s.sync.attachment_error.as_ref(), &sensitive),
            peers: peer_errors,
            details,
        },
    };
    serde_json::to_vec_pretty(&report).map_err(io::Error::other)
}

pub fn export(s: &State, destination: &Path) -> io::Result<()> {
    let bytes = generate(s)?;
    let parent = destination
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    let mut temp = tempfile::NamedTempFile::new_in(parent)?;
    temp.write_all(&bytes)?;
    temp.as_file().sync_all()?;
    temp.persist(destination).map_err(|error| error.error)?;
    Ok(())
}

pub fn begin_export(s: &mut State, tx: &mut Tx) {
    s.sync.diagnostics_status = None;
    tx.save_file(
        FileDialogOptions {
            title: "Export sync diagnostics".into(),
            directory: s.workspace.clone(),
            file_name: Some("munin-diagnostics.json".into()),
            ..Default::default()
        }
        .filter("Diagnostics JSON", &[EXTENSION]),
        |s, answer, _| match answer {
            Ok(Some(path)) => match export(s, &path) {
                Ok(()) => {
                    s.sync.diagnostics_status = Some("Diagnostics saved.".into());
                }
                Err(error) => {
                    s.sync.diagnostics_status =
                        Some(format!("Could not export diagnostics: {error}"));
                }
            },
            Ok(None) => {}
            Err(error) => {
                s.sync.diagnostics_status = Some(format!("Could not export diagnostics: {error}"));
            }
        },
    );
}

impl Sync {
    pub(super) fn log_diagnostic(&mut self, context: impl Into<String>, detail: impl Into<String>) {
        if self.diagnostic_log.len() >= 32 {
            self.diagnostic_log.remove(0);
        }
        self.diagnostic_log.push(DiagnosticEntry {
            context: context.into(),
            detail: detail.into(),
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sync;
    use std::time::Instant;

    #[test]
    fn diagnostics_are_sanitized_and_keep_only_safe_metadata() {
        let directory = tempfile::tempdir().unwrap();
        fs::write(
            directory.path().join("private-note.md"),
            "TOP SECRET NOTE BODY",
        )
        .unwrap();
        let (key, bytes) = attachments::test_png(7);
        attachments::install(directory.path(), &key, &bytes).unwrap();
        let mut state = State::restore(
            Some(directory.path().to_path_buf()),
            Some("private-note.md".into()),
        );
        state.sync.set_enabled(true).unwrap();
        let device = state.sync.device_id().unwrap();
        let peer_id = iroh::SecretKey::generate().public();
        let peer_name = "Alex's private laptop".to_string();
        state
            .sync
            .handle_event(sync::network::Event::Peer(sync::Peer {
                addr: peer_id.into(),
                name: peer_name.clone(),
            }))
            .unwrap();
        let invitation = format!("munin1-{}", "a".repeat(64));
        state.sync.invitation = Some((invitation.clone(), Instant::now()));
        let workspace_path = directory.path().display().to_string();
        let raw = format!(
            "connect failed at {workspace_path}/private-note.md using {invitation} key {device} peer {peer_id} https://relay.example/abc 192.0.2.10:443 for {peer_name}"
        );
        state.sync.error = Some(format!("sync failed for {workspace_path}"));
        state
            .sync
            .peer_errors
            .insert(peer_id.to_string(), format!("{peer_name}: {raw}"));
        state.sync.log_diagnostic("connect", raw);
        let bytes = generate(&state).unwrap();
        let text = String::from_utf8(bytes.clone()).unwrap();
        let report: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(report["schema"], SCHEMA);
        assert_eq!(report["app_version"], env!("CARGO_PKG_VERSION"));
        assert_eq!(report["workspace"]["notes"], 1);
        assert_eq!(report["workspace"]["images"], 1);
        assert_eq!(report["sync"]["paired_devices"], 1);
        assert_eq!(report["sync"]["invitation_pending"], true);
        assert_eq!(report["errors"]["details"].as_array().unwrap().len(), 1);
        for secret in [
            "TOP SECRET NOTE BODY",
            "private-note.md",
            workspace_path.as_str(),
            directory.path().file_name().unwrap().to_str().unwrap(),
            device.as_str(),
            peer_id.to_string().as_str(),
            invitation.as_str(),
            peer_name.as_str(),
            "relay.example",
            "192.0.2.10",
        ] {
            assert!(
                !text.contains(secret),
                "diagnostics leaked {secret:?}: {text}"
            );
        }
        assert!(text.contains("[redacted]") || text.contains("[invitation]"));
        assert!(text.contains("[url]"));
        assert!(text.contains("[address]"));
    }

    #[test]
    fn export_corrupt_or_missing_workspace_still_writes_minimal_report() {
        let state = State::restore(None, None);
        let directory = tempfile::tempdir().unwrap();
        let target = directory.path().join("diagnostics.json");
        export(&state, &target).unwrap();
        let report: serde_json::Value = serde_json::from_slice(&fs::read(target).unwrap()).unwrap();
        assert_eq!(report["workspace"]["open"], false);
        assert_eq!(report["workspace"]["notes"], 0);
        assert_eq!(report["sync"]["enabled"], false);
        assert_eq!(report["errors"]["sync"], serde_json::Value::Null);
    }
}
