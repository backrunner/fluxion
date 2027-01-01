use crate::tooltip::HoverTooltipExt;
use crate::ui_style::{
    CollapseState, collapse_card, control, error_banner, key_hint, preference_row, scroll_mask,
    separator, settings_group,
};
use crate::{backend::Command, i18n::t, model::bytes};
use fluxion_core::*;
use gpui::{prelude::*, *};
use gpui_component::{
    button::*,
    checkbox::Checkbox,
    input::{Input, InputEvent, InputState},
    switch::Switch,
    *,
};
use std::{collections::BTreeMap, path::PathBuf};

const INPUT_FIELDS: &[(&str, &str, &str, bool, bool)] = &[
    ("source", "new.linkPlaceholder", "", false, false),
    ("directory", "new.chooseFolder", "", false, false),
    ("filename", "new.autoDetected", "", false, false),
    ("connections", "new.maxConnections", "16", false, false),
    ("down", "common.unlimited", "", false, false),
    ("up", "common.unlimited", "", false, false),
    ("headers", "fields.headerPlaceholder", "", true, true),
    ("cookie", "common.optional", "", false, true),
    ("referer", "common.optional", "", false, false),
    ("agent", "common.optional", "", false, false),
    ("username", "common.optional", "", false, false),
    ("password", "common.optional", "", false, true),
    ("privatekey", "common.optional", "", false, false),
    ("passphrase", "common.optional", "", false, true),
    ("trackers", "common.onePerLine", "", true, true),
    ("ratio", "fields.noLimit", "", false, false),
    ("allow", "common.onePerLine", "", true, false),
    ("deny", "common.onePerLine", "", true, false),
    ("clients", "common.onePerLine", "", true, false),
    ("peerids", "common.onePerLine", "", true, false),
];

pub enum FormEvent {
    Submit(Box<Command>),
    Cancel,
}
pub enum FormKind {
    Create,
    Settings(SettingsSnapshot),
    Limits(TaskId),
}

pub struct Form {
    pub kind: FormKind,
    pub locale: String,
    pub inputs: BTreeMap<&'static str, Entity<InputState>>,
    pub error: String,
    pub busy: bool,
    advanced: CollapseState,
    scroll: ScrollHandle,
    preview_scroll: UniformListScrollHandle,
    proxy: bool,
    seeding: bool,
    pub preview: Option<MagnetPreview>,
    pub preview_generation: u64,
    pub resolving: bool,
    subscriptions: Vec<Subscription>,
    browser_source: Option<String>,
}
impl EventEmitter<FormEvent> for Form {}

impl Form {
    pub fn new(
        kind: FormKind,
        locale: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let mut inputs = BTreeMap::new();
        for &(key, placeholder, value, multiline, secret) in INPUT_FIELDS {
            inputs.insert(
                key,
                cx.new(|cx| {
                    let mut input = InputState::new(window, cx)
                        .placeholder(t(&locale, placeholder))
                        .multi_line(multiline);
                    if !multiline {
                        input = input.masked(secret);
                    }
                    input.set_value(value, window, cx);
                    input
                }),
            );
        }
        let mut form = Self {
            kind,
            locale,
            inputs,
            error: String::new(),
            busy: false,
            advanced: CollapseState::default(),
            scroll: ScrollHandle::new(),
            preview_scroll: UniformListScrollHandle::new(),
            proxy: true,
            seeding: true,
            preview: None,
            preview_generation: 0,
            resolving: false,
            subscriptions: vec![],
            browser_source: None,
        };
        let directory = crate::sandbox::downloads_dir();
        form.set(
            "directory",
            directory.to_string_lossy().into_owned(),
            window,
            cx,
        );
        if let FormKind::Settings(settings) = &form.kind {
            let settings = settings.clone();
            form.proxy = settings.use_system_proxy;
            form.set("down", limit_text(settings.download_limit), window, cx);
            form.set("up", limit_text(settings.upload_limit), window, cx);
            form.set(
                "trackers",
                settings
                    .bt_trackers
                    .iter()
                    .map(|u| u.as_str())
                    .collect::<Vec<_>>()
                    .join("\n"),
                window,
                cx,
            );
            form.set("allow", settings.bt_ip_allow.join("\n"), window, cx);
            form.set("deny", settings.bt_ip_deny.join("\n"), window, cx);
            form.set(
                "clients",
                settings.bt_blocked_clients.join("\n"),
                window,
                cx,
            );
            form.set(
                "peerids",
                settings.bt_blocked_peer_ids.join("\n"),
                window,
                cx,
            );
        }
        let source = form.inputs["source"].clone();
        form.subscriptions.push(
            cx.subscribe_in(&source, window, |this, _, event, window, cx| {
                if matches!(event, InputEvent::Change) {
                    if this
                        .browser_source
                        .as_ref()
                        .is_some_and(|original| original != &this.value("source", cx))
                    {
                        // Never carry a browser request's credentials to an edited URL.
                        for key in ["cookie", "headers", "referer", "agent"] {
                            this.set(key, "", window, cx);
                        }
                        this.browser_source = None;
                        this.error = t(&this.locale, "native.browserCredentialsCleared");
                    }
                    this.preview = None;
                    this.preview_generation = 0;
                    this.resolving = false;
                    let src = this.value("source", cx);
                    let src_trimmed = src.trim();
                    let is_bt = src_trimmed.starts_with("magnet:")
                        || (src_trimmed.ends_with(".torrent")
                            && std::path::Path::new(src_trimmed).is_absolute());
                    let conn = this.value("connections", cx);
                    if is_bt && conn.trim() == "16" {
                        this.set("connections", "128", window, cx);
                    } else if !is_bt && conn.trim() == "128" {
                        this.set("connections", "16", window, cx);
                    }
                    cx.notify();
                }
            }),
        );
        form
    }
    pub fn inherit_browser(
        &mut self,
        download: fluxion_browser::Download,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.set("source", download.url.clone(), window, cx);
        self.set(
            "filename",
            download.filename.unwrap_or_default(),
            window,
            cx,
        );
        let mut extra = Vec::new();
        for header in download.headers {
            let field = match header.name.to_ascii_lowercase().as_str() {
                "cookie" => Some("cookie"),
                "referer" => Some("referer"),
                "user-agent" => Some("agent"),
                _ => None,
            };
            if let Some(field) = field {
                self.set(field, header.value, window, cx);
            } else {
                extra.push(format!("{}: {}", header.name, header.value));
            }
        }
        self.set("headers", extra.join("\n"), window, cx);
        self.browser_source = Some(download.url);
        cx.notify();
    }
    pub fn set_locale(&mut self, locale: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.locale = locale.into();
        for &(key, placeholder, ..) in INPUT_FIELDS {
            self.inputs[key].update(cx, |input, cx| {
                input.set_placeholder(t(locale, placeholder), window, cx);
            });
        }
        cx.notify();
    }
    pub fn set(
        &self,
        key: &str,
        value: impl Into<SharedString>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.inputs[key].update(cx, |input, cx| input.set_value(value, window, cx));
    }
    fn value(&self, key: &str, cx: &App) -> String {
        self.inputs[key].read(cx).value().to_string()
    }
    pub fn focus(&self, window: &mut Window, cx: &mut Context<Self>) {
        let field = if matches!(self.kind, FormKind::Create) {
            "source"
        } else {
            "down"
        };
        self.inputs[field].update(cx, |input, cx| input.focus(window, cx));
    }
    /// The engine this source will use, shown while the link is edited.
    fn protocol(source: &str) -> Option<&'static str> {
        let source = source.trim();
        if source.starts_with("magnet:")
            || (source.ends_with(".torrent") && std::path::Path::new(source).is_absolute())
        {
            return Some("BitTorrent");
        }
        [
            ("https://", "HTTPS"),
            ("http://", "HTTP"),
            ("sftp://", "SFTP"),
            ("ftp://", "FTP"),
        ]
        .into_iter()
        .find_map(|(scheme, name)| source.starts_with(scheme).then_some(name))
    }
    /// Settings edited here but not yet sent to Core.
    pub(crate) fn has_changes(&self, saved: &SettingsSnapshot, cx: &App) -> bool {
        match self.command(cx) {
            Ok(Command::Settings(edited)) => {
                serde_json::to_value(edited).ok() != serde_json::to_value(saved).ok()
            }
            // Invalid input still needs Save, which explains what to correct.
            _ => true,
        }
    }
    fn field(&self, key: &'static str, label: &str, cx: &App) -> AnyElement {
        let protocol = (key == "source")
            .then(|| Self::protocol(&self.value(key, cx)))
            .flatten();
        v_flex()
            .gap_1p5()
            .w_full()
            .min_w_0()
            .child(
                h_flex()
                    .h(px(18.))
                    .gap_2()
                    .text_size(px(13.))
                    .text_color(cx.theme().muted_foreground)
                    .child(t(&self.locale, label))
                    .when_some(protocol, |row, name| {
                        row.child(key_hint(name, cx.theme().link))
                    }),
            )
            .child(
                Input::new(&self.inputs[key])
                    .w_full()
                    .h(px(32.))
                    .text_size(px(13.))
                    .disabled(self.busy)
                    .when(
                        matches!(
                            key,
                            "headers" | "trackers" | "allow" | "deny" | "clients" | "peerids"
                        ),
                        |input| input.h(px(76.)),
                    ),
            )
            .into_any_element()
    }
    fn pick(&mut self, field: &'static str, window: &mut Window, cx: &mut Context<Self>) {
        let folder = field == "directory";
        let receiver = cx.prompt_for_paths(PathPromptOptions {
            files: !folder,
            directories: folder,
            multiple: false,
            prompt: Some(
                t(
                    &self.locale,
                    if folder {
                        "new.browseFolder"
                    } else if field == "privatekey" {
                        "fields.privateKeyPath"
                    } else {
                        "new.chooseTorrent"
                    },
                )
                .into(),
            ),
        });
        cx.spawn_in(window, async move |view, cx| {
            if let Ok(Ok(Some(paths))) = receiver.await
                && let Some(path) = paths.first()
            {
                let value = path.to_string_lossy().into_owned();
                let _ = view.update_in(cx, |this, window, cx| {
                    #[cfg(feature = "app-store")]
                    if crate::sandbox::remember(path).is_err() {
                        this.error = t(&this.locale, "native.fileAccessDenied");
                        cx.notify();
                        return;
                    }
                    this.set(field, value, window, cx);
                    cx.notify();
                });
            }
        })
        .detach();
    }
    pub(crate) fn submit(&mut self, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        let result = self.command(cx);
        match result {
            Ok(command) => {
                self.error.clear();
                self.busy = true;
                cx.emit(FormEvent::Submit(Box::new(command)));
            }
            Err(error) => self.error = validation_message(&self.locale, &error.to_string()),
        }
        cx.notify();
    }
    pub(crate) fn command(&self, cx: &App) -> anyhow::Result<Command> {
        let down = parse_limit(&self.value("down", cx))?;
        let up = parse_limit(&self.value("up", cx))?;
        let limits = TaskRateLimit {
            download_bytes_per_second: down,
            upload_bytes_per_second: up,
        };
        if let FormKind::Limits(id) = self.kind {
            return Ok(Command::Limits(id, limits));
        }
        let trackers = parse_trackers(&self.value("trackers", cx))?;
        if matches!(&self.kind, FormKind::Settings(_)) {
            let allow = lines(&self.value("allow", cx));
            let deny = lines(&self.value("deny", cx));
            for rule in allow.iter().chain(deny.iter()) {
                anyhow::ensure!(
                    cidr_contains(rule, "127.0.0.1".parse().unwrap()).is_some()
                        || cidr_contains(rule, "::1".parse().unwrap()).is_some(),
                    "Enter valid IP addresses or CIDR ranges"
                );
            }
            return Ok(Command::Settings(SettingsSnapshot {
                download_limit: down,
                upload_limit: up,
                use_system_proxy: self.proxy,
                bt_trackers: trackers,
                bt_ip_allow: allow,
                bt_ip_deny: deny,
                bt_blocked_clients: lines(&self.value("clients", cx)),
                bt_blocked_peer_ids: lines(&self.value("peerids", cx)),
            }));
        }
        let values = self
            .inputs
            .keys()
            .map(|key| (*key, self.value(key, cx)))
            .collect();
        let selection = self.preview.as_ref().map(|p| {
            p.files
                .iter()
                .filter(|f| f.selected)
                .map(|f| f.index)
                .collect::<Vec<_>>()
        });
        if let Some(selection) = &selection {
            anyhow::ensure!(!selection.is_empty(), "Select at least one file");
        }
        let mut input = build_input(
            &values,
            limits,
            trackers,
            self.proxy,
            self.seeding,
            selection.unwrap_or_default(),
        )?;
        if let Some(original) = &self.browser_source {
            anyhow::ensure!(original == &self.value("source", cx), "Browser URL changed");
            // Ordinary creation handles persistence only after Submit. Preserve
            // the inherited request's privacy and final-origin restriction.
            if let TaskKind::Http(config) = &mut input.kind {
                input.credentials.headers.append(&mut config.headers);
                input
                    .credentials
                    .extra
                    .insert(SECRET_HTTP_SOURCE_URL.into(), original.clone());
                config.url.set_query(None);
                config.url.set_fragment(None);
                config.redirect_limit = 0;
            }
        }
        Ok(Command::Create(Box::new(input)))
    }
}

fn validation_message(locale: &str, error: &str) -> String {
    let key = match error {
        "Enter an HTTP, HTTPS, FTP, SFTP or magnet link" => "validation.link",
        "Choose an absolute download directory" => "validation.directory",
        "Rate limits must be positive numbers (KB/s)" => "validation.rate",
        "Trackers need an HTTP, HTTPS or UDP URL" => "validation.tracker",
        "Enter valid IP addresses or CIDR ranges" => "validation.ip",
        "Select at least one file" => "validation.files",
        "The magnet link needs a BitTorrent info hash" => "validation.magnet",
        "Choose an existing .torrent file" => "validation.torrent",
        "Share ratio must be greater than zero" => "validation.ratio",
        "Connections must be a positive integer" => "validation.connections",
        "Connections must be between 1 and 65535" => "validation.httpConnections",
        "The URL needs a host" => "validation.host",
        "Each request header needs Name: value" => "validation.header",
        "Invalid request header" => "validation.headerInvalid",
        "Request fields cannot contain newlines" => "validation.newline",
        "The transfer URL must point to a file" => "validation.path",
        "FTPS is not supported. Use FTP or SFTP." => "validation.ftps",
        "Invalid tracker URL" => "validation.tracker",
        "Browser URL changed" => "native.browserCredentialsCleared",
        "Invalid magnet link" => "validation.magnet",
        "Enter a valid share ratio" => "validation.ratio",
        "Use an HTTP, HTTPS, FTP, SFTP or magnet link" => "validation.link",
        _ => return error.into(),
    };
    t(locale, key)
}

pub fn limit_text(value: Option<u64>) -> String {
    value
        .map(|v| format!("{}", v as f64 / 1024.))
        .unwrap_or_default()
}
pub fn parse_limit(value: &str) -> anyhow::Result<Option<u64>> {
    if value.trim().is_empty() {
        return Ok(None);
    }
    let value = value
        .trim()
        .parse::<f64>()
        .map_err(|_| anyhow::anyhow!("Rate limits must be positive numbers (KB/s)"))?;
    anyhow::ensure!(
        value.is_finite() && value > 0. && value <= u64::MAX as f64 / 1024.,
        "Rate limits must be positive numbers (KB/s)"
    );
    Ok(Some((value * 1024.).max(1.) as u64))
}
fn lines(value: &str) -> Vec<String> {
    value
        .lines()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .collect()
}
fn parse_trackers(value: &str) -> anyhow::Result<Vec<url::Url>> {
    lines(value)
        .iter()
        .map(|v| {
            let url = url::Url::parse(v).map_err(|_| anyhow::anyhow!("Invalid tracker URL"))?;
            anyhow::ensure!(
                matches!(url.scheme(), "http" | "https" | "udp") && url.host_str().is_some(),
                "Trackers need an HTTP, HTTPS or UDP URL"
            );
            Ok(url)
        })
        .collect()
}

pub fn build_input(
    values: &BTreeMap<&str, String>,
    limits: TaskRateLimit,
    trackers: Vec<url::Url>,
    proxy: bool,
    seeding: bool,
    selected_files: Vec<u32>,
) -> anyhow::Result<CreateTaskInput> {
    let value = |key| values.get(key).map(|s| s.trim()).unwrap_or("");
    let optional = |key| {
        let v = value(key);
        if v.is_empty() {
            None
        } else {
            Some(v.to_owned())
        }
    };
    let source = value("source");
    let directory = PathBuf::from(value("directory"));
    anyhow::ensure!(
        directory.is_absolute(),
        "Choose an absolute download directory"
    );
    let mut credentials = TaskCredentials::default();
    let kind = if source.starts_with("magnet:")
        || (source.ends_with(".torrent") && std::path::Path::new(&source).is_absolute())
    {
        let source = if source.starts_with("magnet:") {
            let url =
                url::Url::parse(source).map_err(|_| anyhow::anyhow!("Invalid magnet link"))?;
            anyhow::ensure!(
                url.query_pairs()
                    .any(|(k, v)| k == "xt" && v.starts_with("urn:btih:")),
                "The magnet link needs a BitTorrent info hash"
            );
            BtSource::Magnet(source.to_owned())
        } else {
            let path = PathBuf::from(source);
            anyhow::ensure!(
                path.is_absolute() && path.is_file(),
                "Choose an existing .torrent file"
            );
            BtSource::TorrentFile(path)
        };
        let ratio = optional("ratio")
            .map(|s| s.parse::<f64>())
            .transpose()
            .map_err(|_| anyhow::anyhow!("Enter a valid share ratio"))?;
        anyhow::ensure!(
            ratio.is_none_or(|v| v.is_finite() && v > 0.),
            "Share ratio must be greater than zero"
        );
        TaskKind::Bt(BtTaskConfig {
            source,
            selected_files,
            trackers,
            max_connections: Some(
                value("connections")
                    .parse::<u32>()
                    .ok()
                    .filter(|v| *v > 0)
                    .ok_or_else(|| anyhow::anyhow!("Connections must be a positive integer"))?,
            ),
            share_ratio_limit: ratio,
            enable_seeding: seeding,
            anti_leech: Default::default(),
            ip_filter: Default::default(),
        })
    } else {
        let mut url = url::Url::parse(source)
            .map_err(|_| anyhow::anyhow!("Enter an HTTP, HTTPS, FTP, SFTP or magnet link"))?;
        anyhow::ensure!(url.host_str().is_some(), "The URL needs a host");
        match url.scheme() {
            "http" | "https" => {
                let mut headers = vec![];
                for line in value("headers")
                    .lines()
                    .filter(|line| !line.trim().is_empty())
                {
                    let (name, value) = line
                        .split_once(':')
                        .ok_or_else(|| anyhow::anyhow!("Each request header needs Name: value"))?;
                    anyhow::ensure!(
                        !name.trim().is_empty()
                            && !value.contains('\r')
                            && name
                                .trim()
                                .bytes()
                                .all(|b| b.is_ascii_alphanumeric()
                                    || b"!#$%&'*+-.^_`|~".contains(&b)),
                        "Invalid request header"
                    );
                    headers.push(HeaderPair {
                        name: name.trim().into(),
                        value: value.trim().into(),
                    });
                }
                for (key, name) in [
                    ("cookie", "Cookie"),
                    ("referer", "Referer"),
                    ("agent", "User-Agent"),
                ] {
                    if let Some(v) = optional(key) {
                        anyhow::ensure!(
                            !v.contains(['\r', '\n']),
                            "Request fields cannot contain newlines"
                        );
                        headers.push(HeaderPair {
                            name: name.into(),
                            value: v,
                        });
                    }
                }
                let connections = value("connections")
                    .parse::<u16>()
                    .ok()
                    .filter(|v| *v > 0)
                    .ok_or_else(|| anyhow::anyhow!("Connections must be between 1 and 65535"))?;
                TaskKind::Http(HttpTaskConfig {
                    url,
                    method: HttpMethod::Get,
                    headers,
                    max_connections: Some(connections),
                    min_split_size: None,
                    redirect_limit: 10,
                })
            }
            "ftp" | "sftp" => {
                anyhow::ensure!(
                    url.path() != "/" && !url.path().ends_with('/'),
                    "The transfer URL must point to a file"
                );
                let username = optional("username").or_else(|| {
                    (!url.username().is_empty()).then(|| percent_decode_lossy(url.username()))
                });
                credentials.username = username.clone();
                credentials.password =
                    optional("password").or_else(|| url.password().map(percent_decode_lossy));
                credentials.private_key_passphrase = optional("passphrase");
                let _ = url.set_username("");
                let _ = url.set_password(None);
                if url.scheme() == "ftp" {
                    TaskKind::Ftp(FtpTaskConfig {
                        url,
                        username,
                        passive: true,
                        ftps: false,
                    })
                } else {
                    TaskKind::Sftp(SftpTaskConfig {
                        url,
                        username,
                        private_key_path: optional("privatekey").map(PathBuf::from),
                    })
                }
            }
            "ftps" => anyhow::bail!("FTPS is not supported. Use FTP or SFTP."),
            _ => anyhow::bail!("Use an HTTP, HTTPS, FTP, SFTP or magnet link"),
        }
    };
    let mut input = CreateTaskInput {
        kind,
        save_dir: directory,
        file_name: optional("filename").map(|s| sanitize_file_name(&s)),
        limits,
        proxy: if proxy {
            ProxyPolicy::UseGlobal
        } else {
            ProxyPolicy::Direct
        },
        credentials,
    };
    input.isolate_sensitive_headers();
    Ok(input)
}

impl Render for Form {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let creating = matches!(self.kind, FormKind::Create);
        let settings = matches!(self.kind, FormKind::Settings(_));
        let source = self.value("source", cx);
        let bt = source.starts_with("magnet:")
            || (source.ends_with(".torrent") && std::path::Path::new(&source).is_absolute());
        let ftp = source.starts_with("ftp:") || source.starts_with("sftp:");
        let mut body = v_flex().w_full().flex_shrink_0().gap_4();
        if self.browser_source.is_some() {
            body = body.child(
                div()
                    .text_sm()
                    .text_color(cx.theme().muted_foreground)
                    .child(t(&self.locale, "native.browserDownload")),
            );
        }
        if creating {
            body = body
                .child(
                    h_flex()
                        .gap_2()
                        .items_end()
                        .child(self.field("source", "new.link", cx))
                        .child(
                            control("torrent")
                                .h(px(32.))
                                .icon(IconName::FolderOpen)
                                .label(".torrent")
                                .hover_tooltip(
                                    "torrent-tooltip",
                                    t(&self.locale, "new.chooseTorrent"),
                                )
                                .disabled(self.busy)
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.pick("source", window, cx)
                                })),
                        ),
                )
                .child(
                    h_flex()
                        .gap_2()
                        .items_end()
                        .child(self.field("directory", "new.saveTo", cx))
                        .child(
                            control("folder")
                                .h(px(32.))
                                .label(t(&self.locale, "new.browse"))
                                .disabled(self.busy)
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.pick("directory", window, cx)
                                })),
                        ),
                )
                .child(self.field("filename", "new.fileName", cx));
            if source.starts_with("magnet:") {
                body = body.child(
                    control("preview")
                        .label(t(
                            &self.locale,
                            if self.resolving {
                                "new.resolving"
                            } else {
                                "new.files"
                            },
                        ))
                        .disabled(self.resolving || self.busy)
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.resolving = true;
                            static NEXT_PREVIEW: std::sync::atomic::AtomicU64 =
                                std::sync::atomic::AtomicU64::new(1);
                            this.preview_generation =
                                NEXT_PREVIEW.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                            cx.emit(FormEvent::Submit(Box::new(Command::Preview(
                                this.preview_generation,
                                this.value("source", cx),
                            ))));
                            cx.notify();
                        })),
                );
            }
            if let Some(preview) = &self.preview {
                let view = cx.entity();
                let file_count = preview.files.len();
                let files = uniform_list("preview-files", file_count, move |range, _, cx| {
                    view.update(cx, |this, cx| {
                        let Some(preview) = &this.preview else {
                            return Vec::new();
                        };
                        range
                            .filter_map(|row| {
                                let file = preview.files.get(row)?;
                                let index = file.index;
                                Some(
                                    div().h(px(28.)).child(
                                        Checkbox::new(("file", index as usize))
                                            .label(format!(
                                                "{} · {}",
                                                file.name,
                                                bytes(Some(file.size))
                                            ))
                                            .checked(file.selected)
                                            .disabled(this.busy)
                                            .on_click(cx.listener(move |this, checked, _, cx| {
                                                if let Some(file) = this
                                                    .preview
                                                    .as_mut()
                                                    .and_then(|p| p.files.get_mut(row))
                                                    && file.index == index
                                                {
                                                    file.selected = *checked;
                                                    cx.notify();
                                                }
                                            })),
                                    ),
                                )
                            })
                            .collect()
                    })
                })
                .w_full()
                .h(px((file_count.min(6) as f32 * 28.).min(150.)))
                .track_scroll(self.preview_scroll.clone());
                body = body.child(scroll_mask(
                    files,
                    &self.preview_scroll.0.borrow().base_handle,
                    cx.theme().background,
                ));
            }
        }
        // Assemble the disclosure content separately from the main form and footer.
        let mut options = v_flex()
            .w_full()
            .flex_shrink_0()
            .gap_4()
            .when(settings, |view| view.gap_7());
        if creating {
            options = options.child(self.field("connections", "new.maxConnections", cx));
            if !bt && !ftp {
                options = options
                    .child(self.field("headers", "fields.customHeaders", cx))
                    .child(self.field("cookie", "fields.cookie", cx))
                    .child(
                        h_flex()
                            .gap_3()
                            .child(self.field("referer", "fields.referer", cx))
                            .child(self.field("agent", "fields.userAgent", cx)),
                    );
            } else if ftp {
                options = options.child(
                    h_flex()
                        .gap_3()
                        .child(self.field("username", "credentials.username", cx))
                        .child(self.field("password", "credentials.password", cx)),
                );
                if source.starts_with("sftp:") {
                    options = options
                        .child(
                            h_flex()
                                .gap_2()
                                .items_end()
                                .child(self.field("privatekey", "fields.privateKeyPath", cx))
                                .child(
                                    control("choose-private-key")
                                        .h(px(32.))
                                        .label(t(&self.locale, "new.browse"))
                                        .disabled(self.busy)
                                        .on_click(cx.listener(|this, _, window, cx| {
                                            this.pick("privatekey", window, cx)
                                        })),
                                ),
                        )
                        .child(self.field("passphrase", "credentials.keyPassphrase", cx));
                }
            } else {
                options = options
                    .child(self.field("trackers", "fields.extraTrackers", cx))
                    .child(self.field("ratio", "fields.shareRatio", cx))
                    .child(
                        Switch::new("seeding")
                            .small()
                            .text_size(px(13.))
                            .label(t(&self.locale, "fields.seedAfter"))
                            .checked(self.seeding)
                            .disabled(self.busy)
                            .on_click(cx.listener(|this, value, _, cx| {
                                this.seeding = *value;
                                cx.notify();
                            })),
                    );
            }
        }
        let mut transfer = v_flex().w_full().gap_3().child(
            h_flex()
                .w_full()
                .items_start()
                .gap_3()
                .child(self.field("down", "native.downloadLimitUnit", cx))
                .child(self.field("up", "native.uploadLimitUnit", cx)),
        );
        if creating || settings {
            transfer = transfer.child(separator(cx)).child(preference_row(
                t(&self.locale, "settings.proxy.useSystem"),
                Some(t(&self.locale, "settings.proxy.copy")),
                Switch::new("proxy")
                    .small()
                    .checked(self.proxy)
                    .disabled(self.busy)
                    .on_click(cx.listener(|this, value, _, cx| {
                        this.proxy = *value;
                        cx.notify();
                    }))
                    .hover_tooltip("proxy-tooltip", t(&self.locale, "settings.proxy.useSystem")),
                cx,
            ));
        }
        options = if settings {
            options.child(settings_group(
                t(&self.locale, "settings.transfer.title"),
                Some(t(&self.locale, "settings.transfer.copy")),
                transfer,
                cx,
            ))
        } else {
            options.child(transfer)
        };
        if settings {
            options = options.child(settings_group(
                t(&self.locale, "settings.bt.title"),
                Some(t(&self.locale, "settings.bt.copy")),
                v_flex()
                    .w_full()
                    .gap_4()
                    .child(self.field("trackers", "settings.bt.trackers", cx))
                    .child(separator(cx))
                    .child(
                        h_flex()
                            .w_full()
                            .items_start()
                            .gap_3()
                            .child(self.field("allow", "settings.bt.allow", cx))
                            .child(self.field("deny", "settings.bt.deny", cx)),
                    )
                    .child(
                        h_flex()
                            .w_full()
                            .items_start()
                            .gap_3()
                            .child(self.field("clients", "settings.bt.blockedClients", cx))
                            .child(self.field("peerids", "settings.bt.blockedPeerIds", cx)),
                    )
                    .child(
                        div()
                            .w_full()
                            .text_xs()
                            .text_color(cx.theme().muted_foreground)
                            .child(t(&self.locale, "native.peerFilterPolicy")),
                    ),
                cx,
            ));
        }

        if creating {
            let header =
                control("advanced")
                    .ghost()
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.advanced.toggle();
                        if !this.advanced.open
                            && this.inputs.iter().any(|(key, input)| {
                                !matches!(*key, "source" | "directory" | "filename")
                                    && input.focus_handle(cx).contains_focused(window, cx)
                            })
                        {
                            this.focus(window, cx);
                        }
                        cx.notify();
                    }));
            body = body.child(collapse_card(
                &mut self.advanced,
                header,
                t(&self.locale, "new.advanced"),
                None,
                options,
                window,
                cx,
            ));
        } else {
            body = body.child(options);
        }

        // Leave the title, footer and an outer margin visible in short windows.
        let height = window.viewport_size().height - px(290.);
        let content = if settings {
            body.into_any_element()
        } else {
            scroll_mask(
                div()
                    .id("form-scroll")
                    .max_h(height.max(px(180.)))
                    .overflow_y_scroll()
                    .track_scroll(&self.scroll)
                    .child(body),
                &self.scroll,
                cx.theme().background,
            )
            .into_any_element()
        };
        v_flex()
            .w_full()
            .flex_shrink_0()
            .gap_4()
            .child(content)
            .when(!self.error.is_empty(), |view| {
                view.child(error_banner(None, self.error.clone(), None, cx))
            })
            .when(!settings, |view| {
                view.child(
                    h_flex()
                        .w_full()
                        .flex_shrink_0()
                        .justify_end()
                        .gap_2()
                        .pt_4()
                        .border_t_1()
                        .border_color(cx.theme().border.opacity(0.7))
                        .child(
                            control("cancel")
                                .h(px(32.))
                                .px_4()
                                .label(t(&self.locale, "common.cancel"))
                                .disabled(self.busy)
                                .on_click(cx.listener(|_, _, _, cx| cx.emit(FormEvent::Cancel))),
                        )
                        .child(
                            control("submit")
                                .h(px(32.))
                                .px_4()
                                .primary()
                                .label(t(
                                    &self.locale,
                                    if self.busy {
                                        "common.saving"
                                    } else if creating {
                                        "new.create"
                                    } else {
                                        "common.save"
                                    },
                                ))
                                .disabled(self.busy)
                                .on_click(cx.listener(|this, _, _, cx| this.submit(cx))),
                        ),
                )
            })
    }
}

#[cfg(test)]
mod preview_tests {
    use super::{Command, Form, FormKind, MagnetPreview, MagnetPreviewFile, TaskKind};
    use gpui::{
        AppContext, Modifiers, ScrollStrategy, TestAppContext, VisualTestContext, point, px,
    };
    use gpui_component::Root;

    #[gpui::test]
    fn large_magnet_preview_scrolls_and_selects_the_correct_file(cx: &mut TestAppContext) {
        cx.update(gpui_component::init);
        let mut entity = None;
        let window = cx.add_window(|window, cx| {
            let form = cx.new(|cx| Form::new(FormKind::Create, "en".into(), window, cx));
            form.update(cx, |form, cx| {
                form.set("source", "magnet:?xt=urn:btih:fixture", window, cx)
            });
            entity = Some(form.clone());
            Root::new(form, window, cx)
        });
        cx.run_until_parked();
        let form = entity.unwrap();
        form.update(cx, |form, cx| {
            form.preview = Some(MagnetPreview {
                name: None,
                info_hash: String::new(),
                total_bytes: 10000,
                trackers: vec![],
                files: (0..10000)
                    .map(|index| MagnetPreviewFile {
                        index,
                        name: format!("file-{index}"),
                        size: 1,
                        selected: false,
                    })
                    .collect(),
            });
            cx.notify();
        });
        cx.run_until_parked();
        let handle = form.read_with(cx, |form, _| form.preview_scroll.clone());
        handle.scroll_to_item(7500, ScrollStrategy::Top);
        form.update(cx, |_, cx| cx.notify());
        cx.run_until_parked();
        let offset = handle.0.borrow().base_handle.offset().y;
        assert_eq!(offset, px(-7500. * 28.));
        let bounds = handle.0.borrow().base_handle.bounds();
        let mut visual = VisualTestContext::from_window(*window, cx);
        visual.simulate_click(bounds.origin + point(px(8.), px(8.)), Modifiers::none());
        cx.run_until_parked();
        form.read_with(cx, |form, cx| {
            let Command::Create(input) = form.command(cx).unwrap() else {
                panic!("expected create")
            };
            let TaskKind::Bt(bt) = input.kind else {
                panic!("expected BT")
            };
            assert_eq!(bt.selected_files, [7500]);
        });
    }
}
