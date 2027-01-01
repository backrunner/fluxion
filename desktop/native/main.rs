mod backend;
mod form;
mod i18n;
mod model;
mod sandbox;
mod speed;
#[cfg(test)]
mod tests;
mod tooltip;
mod ui;
mod ui_style;
mod updater;

use gpui::*;
use gpui_component::{Root, Theme, ThemeMode};
use rust_embed::RustEmbed;
use std::borrow::Cow;

#[derive(RustEmbed)]
#[folder = "assets/"]
struct Assets;

struct Shutdown {
    commands: async_channel::Sender<backend::Command>,
    stopped: async_channel::Receiver<()>,
    pending: bool,
    finished: bool,
}
impl Global for Shutdown {}

pub fn request_shutdown(cx: &mut App) {
    let shutdown = cx.global_mut::<Shutdown>();
    if shutdown.pending {
        return;
    }
    shutdown.pending = true;
    shutdown.commands.close();
    let stopped = shutdown.stopped.clone();
    cx.spawn(async move |cx| {
        let _ = stopped.recv().await;
        let _ = cx.update(|cx| {
            cx.global_mut::<Shutdown>().finished = true;
            cx.quit();
        });
    })
    .detach();
}
impl AssetSource for Assets {
    fn load(&self, path: &str) -> anyhow::Result<Option<Cow<'static, [u8]>>> {
        Ok(Self::get(path).map(|file| file.data))
    }
    fn list(&self, path: &str) -> anyhow::Result<Vec<SharedString>> {
        Ok(Self::iter()
            .filter(|p| p.starts_with(path))
            .map(|p| p.to_string().into())
            .collect())
    }
}
actions!(
    fluxion,
    [
        Quit,
        NewDownload,
        Search,
        ToggleDetail,
        Settings,
        SelectAll,
        Remove,
        NextTask,
        PreviousTask,
        ToggleTask
    ]
);

fn main() -> anyhow::Result<()> {
    #[cfg(feature = "app-store")]
    let file_access_error = sandbox::restore().err().map(|e| e.to_string());
    let data = backend::data_dir();
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()?;
    let preferences = runtime.block_on(model::Preferences::load_with_legacy(&data));
    let backend = backend::Backend::start(&runtime, data);
    let commands = backend.commands.clone();
    let stopped = backend.stopped.clone();
    Application::new().with_assets(Assets).run(move |cx| {
        gpui_component::init(cx);
        apply_theme(&preferences.appearance, None, cx);
        cx.set_global(Shutdown {
            commands: backend.commands.clone(),
            stopped: backend.stopped.clone(),
            pending: false,
            finished: false,
        });
        cx.on_action(|_: &Quit, cx| request_shutdown(cx));
        cx.bind_keys([
            KeyBinding::new("cmd-q", Quit, None),
            KeyBinding::new("cmd-n", NewDownload, None),
            KeyBinding::new("cmd-f", Search, None),
            KeyBinding::new("cmd-,", Settings, None),
            KeyBinding::new("cmd-i", ToggleDetail, None),
            KeyBinding::new("cmd-a", SelectAll, Some("Downloads")),
            KeyBinding::new("backspace", Remove, Some("Downloads")),
            KeyBinding::new("down", NextTask, Some("Downloads")),
            KeyBinding::new("up", PreviousTask, Some("Downloads")),
            KeyBinding::new("space", ToggleTask, Some("Downloads")),
        ]);
        cx.set_menus(vec![
            Menu {
                name: "Fluxion".into(),
                items: vec![
                    MenuItem::action("Settings…", Settings),
                    MenuItem::separator(),
                    MenuItem::action("Quit Fluxion", Quit),
                ],
            },
            Menu {
                name: "File".into(),
                items: vec![MenuItem::action("New Download…", NewDownload)],
            },
            Menu {
                name: "View".into(),
                items: vec![
                    MenuItem::action("Search", Search),
                    MenuItem::action("Toggle Details", ToggleDetail),
                ],
            },
        ]);
        let bounds = Bounds::centered(None, size(px(1180.), px(760.)), cx);
        cx.open_window(
            WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(bounds)),
                window_min_size: Some(size(px(760.), px(520.))),
                titlebar: Some(TitlebarOptions {
                    title: Some("Fluxion".into()),
                    appears_transparent: true,
                    traffic_light_position: Some(point(px(18.), px(18.))),
                }),
                app_id: Some("top.backrunner.fluxion".into()),
                ..Default::default()
            },
            move |window, cx| {
                let view = cx.new(|cx| ui::Workspace::new(backend, preferences, window, cx));
                #[cfg(feature = "app-store")]
                if let Some(error) = file_access_error {
                    view.update(cx, |view, cx| view.show_error(error, cx));
                }
                window.on_window_should_close(cx, |_, cx| {
                    if cx.global::<Shutdown>().finished {
                        true
                    } else {
                        request_shutdown(cx);
                        false
                    }
                });
                let root = cx.new(|cx| Root::new(view.clone(), window, cx));
                view.update(cx, |view, cx| view.observe_root(&root, cx));
                root
            },
        )
        .expect("open Fluxion window");
        cx.activate(true);
    });
    commands.close();
    let _ = runtime.block_on(async {
        tokio::time::timeout(std::time::Duration::from_secs(15), stopped.recv()).await
    });
    // Give Core cancellation, writer flushes and SQLite persistence time to finish.
    runtime.shutdown_timeout(std::time::Duration::from_secs(15));
    #[cfg(feature = "app-store")]
    sandbox::clear();
    Ok(())
}

pub fn apply_theme(appearance: &str, window: Option<&mut Window>, cx: &mut App) {
    let mode = match appearance {
        "dark" => ThemeMode::Dark,
        "light" => ThemeMode::Light,
        _ => cx.window_appearance().into(),
    };
    Theme::change(mode, window, cx);
    let dark = Theme::global(cx).is_dark();
    let pick = |light: u32, night: u32| -> Hsla { rgb(if dark { night } else { light }).into() };
    let theme = Theme::global_mut(cx);
    theme.font_size = px(16.);
    theme.font_family = ".SystemUIFont".into();
    theme.radius = px(7.);
    theme.radius_lg = px(14.);
    theme.shadow = true;
    // Ember accent: primary actions, selection and transfers in progress.
    theme.primary = pick(0xcf4417, 0xff8452);
    theme.primary_hover = pick(0xb93a11, 0xff9a70);
    theme.primary_active = pick(0xa3320d, 0xe9713f);
    theme.primary_foreground = pick(0xffffff, 0x1d0e07);
    // Accent text is a step darker than accent fills to stay readable on tints.
    theme.link = pick(0xb53a12, 0xff9166);
    theme.link_hover = theme.primary_hover;
    theme.link_active = theme.primary_active;
    theme.ring = theme.primary;
    theme.caret = theme.primary;
    theme.selection = theme.primary.opacity(0.22);
    theme.progress_bar = theme.primary;
    theme.success = pick(0x12784e, 0x5ccf9b);
    theme.danger = pick(0xc2183c, 0xff8593);
    theme.danger_hover = pick(0xa81233, 0xff9ca7);
    theme.danger_active = pick(0x8f0d2a, 0xe96d7c);
    theme.danger_foreground = pick(0xffffff, 0x25070c);
    // Cool neutrals step from the window canvas up to raised controls.
    theme.sidebar = pick(0xeff1f5, 0x0f1115);
    theme.background = pick(0xffffff, 0x171a20);
    theme.muted = pick(0xf5f6f9, 0x1f232b);
    theme.secondary = pick(0xf1f3f7, 0x252a33);
    theme.secondary_hover = pick(0xe6e9f0, 0x303641);
    theme.secondary_active = pick(0xdbdfe8, 0x3a414e);
    theme.foreground = pick(0x171a21, 0xeceef2);
    theme.secondary_foreground = theme.foreground;
    theme.muted_foreground = pick(0x626b7a, 0x9aa3b2);
    theme.border = pick(0xe2e5ec, 0x2b313b);
    theme.input = pick(0xd6dae3, 0x363d49);
    theme.switch = pick(0xc6cbd5, 0x454d5b);
    theme.switch_thumb = rgb(0xffffff).into();
    // Selection shares the accent in navigation and in the task list.
    theme.sidebar_accent = pick(0xfbe3d9, 0x35231f);
    theme.list_active = pick(0xfff3ee, 0x2a211f);
    theme.popover = pick(0xffffff, 0x1f232b);
    theme.popover_foreground = theme.foreground;
    theme.accent = theme.secondary_hover;
    theme.accent_foreground = theme.foreground;
    theme.list = theme.background;
    theme.list_hover = theme.muted;
    theme.overlay = pick(0x171a21, 0x000000).opacity(if dark { 0.55 } else { 0.28 });
}
