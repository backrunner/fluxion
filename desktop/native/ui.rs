mod detail;
mod list;
mod settings;

use crate::tooltip::HoverTooltipExt;
use crate::{
    backend::{Action as TaskAction, Backend, Command, Message},
    form::{Form, FormEvent, FormKind, limit_text},
    i18n::t,
    model::*,
    ui_style::{TabularExt, hint},
    updater::{Channel, PreparedUpdate, Status as UpdateStatus},
};
use fluxion_core::*;
use gpui::{prelude::*, *};
use gpui_component::{
    button::*,
    checkbox::Checkbox,
    dialog::DialogButtonProps,
    input::{Input, InputEvent, InputState},
    *,
};
use std::{
    collections::{BTreeSet, HashSet},
    rc::Rc,
    time::{Duration, Instant},
};

pub struct Workspace {
    backend: Backend,
    store: crate::model::TaskStore,
    preferences: Preferences,
    settings: SettingsSnapshot,
    filter: Filter,
    settings_open: bool,
    selected: Option<TaskId>,
    checked: BTreeSet<TaskId>,
    selection_mode: bool,
    detail: Option<TaskDetail>,
    detail_panel: crate::ui_style::CollapseState,
    detail_limits: crate::ui_style::CollapseState,
    bt: Option<BtStateSnapshot>,
    search: Entity<InputState>,
    focus: FocusHandle,
    sort: u8,
    update: Option<crate::updater::Release>,
    update_status: UpdateStatus,
    update_prepared: Option<PreparedUpdate>,
    update_checked_at: Option<chrono::DateTime<chrono::Local>>,
    loading: bool,
    busy: bool,
    error: String,
    form: Option<Entity<Form>>,
    browser_reply: Option<tokio::sync::oneshot::Sender<fluxion_browser::Response>>,
    settings_form: Option<Entity<Form>>,
    subscriptions: Vec<Subscription>,
    form_subscription: Option<Subscription>,
    last_bt: Instant,
    list_scroll: UniformListScrollHandle,
    detail_scroll: ScrollHandle,
    settings_scroll: ScrollHandle,
    speed_marked: Option<usize>,
    speed_bounds: Rc<std::cell::Cell<Bounds<Pixels>>>,
}

impl Workspace {
    pub fn new(
        backend: Backend,
        preferences: Preferences,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let search = cx.new(|cx| {
            InputState::new(window, cx).placeholder(t(&preferences.locale, "list.search"))
        });
        if !cfg!(feature = "app-store") && preferences.auto_check_updates {
            let _ = backend
                .commands
                .try_send(Command::CheckUpdate(preferences.update_channel, false));
        }
        let messages = backend.messages.clone();
        cx.defer_in(window, move |_, window, cx| {
            cx.spawn_in(window, async move |view, cx| {
                while let Ok(message) = messages.recv().await {
                    if view
                        .update_in(cx, |this, window, cx| this.receive(message, window, cx))
                        .is_err()
                    {
                        break;
                    }
                }
            })
            .detach();
        });
        let subscriptions = vec![
            cx.subscribe(&search, |_, _, event, cx| {
                if matches!(event, InputEvent::Change) {
                    cx.notify();
                }
            }),
            cx.observe_window_appearance(window, |this, window, cx| {
                if this.preferences.appearance == "system" {
                    crate::apply_theme("system", Some(window), cx);
                    cx.notify();
                }
            }),
        ];
        let focus = cx.focus_handle();
        window.focus(&focus);
        let update_status = if std::env::args().any(|arg| arg == "--fluxion-update-failed") {
            UpdateStatus::Error(t(&preferences.locale, "native.updateRolledBack"))
        } else {
            UpdateStatus::Idle
        };
        Self {
            backend,
            store: Default::default(),
            preferences,
            settings: Default::default(),
            filter: Filter::All,
            settings_open: false,
            selected: None,
            checked: Default::default(),
            selection_mode: false,
            detail: None,
            detail_panel: Default::default(),
            detail_limits: Default::default(),
            bt: None,
            search,
            focus,
            sort: 0,
            update: None,
            update_status,
            update_prepared: None,
            update_checked_at: None,
            loading: true,
            busy: false,
            error: String::new(),
            form: None,
            browser_reply: None,
            settings_form: None,
            subscriptions,
            form_subscription: None,
            last_bt: Instant::now(),
            list_scroll: UniformListScrollHandle::new(),
            detail_scroll: ScrollHandle::new(),
            settings_scroll: ScrollHandle::new(),
            speed_marked: None,
            speed_bounds: Default::default(),
        }
    }
    pub fn observe_root(&mut self, root: &Entity<Root>, cx: &mut Context<Self>) {
        // The window root does not exist during Workspace construction. Attach
        // after Root is created so dialog and notification changes redraw us.
        self.subscriptions
            .push(cx.observe(root, |_, _, cx| cx.notify()));
    }
    fn tr(&self, key: &str) -> String {
        t(&self.preferences.locale, key)
    }
    #[cfg(feature = "app-store")]
    pub fn show_error(&mut self, error: String, cx: &mut Context<Self>) {
        self.error = error;
        cx.notify();
    }
    fn send(&mut self, command: Command, cx: &mut Context<Self>) {
        if let Err(error) = self.backend.commands.try_send(command) {
            self.error = self.tr("native.unavailable");
            match error.into_inner() {
                Command::Create(_)
                | Command::Act(..)
                | Command::Limits(..)
                | Command::Settings(_) => {
                    self.busy = false;
                    for form in [&self.form, &self.settings_form].into_iter().flatten() {
                        form.update(cx, |form, cx| {
                            form.busy = false;
                            form.error.clone_from(&self.error);
                            cx.notify();
                        });
                    }
                }
                Command::Preview(..) => {
                    if let Some(form) = &self.form {
                        form.update(cx, |form, cx| {
                            form.resolving = false;
                            form.error.clone_from(&self.error);
                            cx.notify();
                        });
                    }
                }
                Command::DownloadUpdate(..)
                | Command::InstallUpdate(_)
                | Command::CheckUpdate(..) => {
                    self.update_status = UpdateStatus::Error(self.error.clone());
                }
                _ => (),
            }
        }
        cx.notify();
    }
    fn persist(&mut self, cx: &mut Context<Self>) {
        self.send(Command::Preferences(self.preferences.clone()), cx);
    }
    fn check_for_updates(&mut self, manual: bool, cx: &mut Context<Self>) {
        if cfg!(feature = "app-store") {
            return;
        }
        if self.update_status.installing() || self.update_prepared.is_some() {
            return;
        }
        self.update_status = UpdateStatus::Checking;
        self.send(
            Command::CheckUpdate(self.preferences.update_channel, manual),
            cx,
        );
    }
    fn change_update_channel(&mut self, channel: Channel, cx: &mut Context<Self>) {
        if self.update_status.installing() || self.preferences.update_channel == channel {
            return;
        }
        self.preferences.update_channel = channel;
        self.update = None;
        self.update_prepared = None;
        self.update_checked_at = None;
        self.persist(cx);
        self.check_for_updates(true, cx);
    }
    fn receive(&mut self, message: Message, window: &mut Window, cx: &mut Context<Self>) {
        match message {
            Message::UpdateChecked(channel, manual, result) => {
                if channel != self.preferences.update_channel
                    || self.update_status.installing()
                    || self.update_prepared.is_some()
                {
                    return;
                }
                match result {
                    Ok(release) => {
                        self.update = release;
                        self.update_checked_at = Some(chrono::Local::now());
                        self.update_status = if self.update.is_some() {
                            UpdateStatus::Available
                        } else {
                            UpdateStatus::Current
                        };
                    }
                    Err(_) => {
                        self.update_status = if manual {
                            UpdateStatus::Error(self.tr("native.updateCheckFailed"))
                        } else if self.update.is_some() {
                            UpdateStatus::Available
                        } else {
                            UpdateStatus::Idle
                        };
                    }
                }
            }
            #[cfg(not(feature = "app-store"))]
            Message::UpdateProgress(done, total) => {
                self.update_status = UpdateStatus::Downloading(done, total);
            }
            #[cfg(not(feature = "app-store"))]
            Message::UpdateVerifying => self.update_status = UpdateStatus::Verifying,
            Message::UpdateReady(prepared) => {
                self.update_status = UpdateStatus::Ready;
                self.update_prepared = Some(prepared);
            }
            Message::UpdateError(error) => {
                self.update_status = UpdateStatus::Error(error);
            }
            Message::Restart => crate::request_shutdown(cx),
            Message::Snapshot(tasks, settings) => {
                self.store.tasks = tasks.into_iter().map(Rc::new).collect();
                self.settings = settings;
                self.loading = false;
                self.store.retain_active_speeds();
                self.checked
                    .retain(|id| self.store.tasks.iter().any(|t| t.id == *id));
                if let Some(id) = self.selected {
                    if self.store.tasks.iter().any(|t| t.id == id) {
                        self.send(Command::Detail(id), cx);
                    } else {
                        self.selected = None;
                        self.detail = None;
                        self.bt = None;
                    }
                }
            }
            Message::Event(event) => {
                if let CoreEvent::SettingsChanged(settings) = &event {
                    self.settings = settings.clone();
                }
                self.store.apply(&event);
                // Only an inferred filename needs a detail lookup for a background row.
                if let CoreEvent::TaskStateChanged {
                    task_id,
                    state: TaskState::Downloading,
                } = &event
                    && Some(*task_id) != self.selected
                    && self
                        .store
                        .tasks
                        .iter()
                        .any(|t| t.id == *task_id && t.file_name.is_none())
                {
                    self.send(Command::Detail(*task_id), cx);
                }

                if let Some(detail) = &mut self.detail
                    && let Some(task) = self
                        .store
                        .tasks
                        .iter()
                        .find(|task| task.id == detail.task.id)
                {
                    detail.task.state = task.state.clone();
                    detail.task.downloaded_bytes = task.downloaded_bytes;
                    detail.task.uploaded_bytes = task.uploaded_bytes;
                    detail.task.total_bytes = task.total_bytes;
                    detail.task.error = task.error.clone();
                }
                if let Some(id) = self.selected {
                    if matches!(event,CoreEvent::TaskStateChanged{task_id,..}|CoreEvent::TaskCompleted{task_id,..} if task_id==id)
                    {
                        self.send(Command::Detail(id), cx);
                    }
                    if self.preferences.detail_open
                        && !self.settings_open
                        && self.last_bt.elapsed() > Duration::from_secs(1)
                        && self
                            .store
                            .tasks
                            .iter()
                            .any(|t| t.id == id && t.kind == DownloadKind::Bt && active(&t.state))
                    {
                        self.last_bt = Instant::now();
                        self.send(Command::Bt(id), cx);
                    }
                }
            }
            Message::Detail(id, mut detail) => {
                if let Some(detail) = &mut detail
                    && let Some(summary) = self.store.tasks.iter_mut().find(|t| t.id == id)
                {
                    // Detail reads and live events arrive from independent producers.
                    // Keep event-owned progress/state when a slower read finishes.
                    let summary = Rc::make_mut(summary);
                    summary.file_name.clone_from(&detail.task.file_name);
                    summary.total_bytes = summary.total_bytes.or(detail.task.total_bytes);
                    detail.task.state.clone_from(&summary.state);
                    detail.task.error.clone_from(&summary.error);
                    detail.task.downloaded_bytes = summary.downloaded_bytes;
                    detail.task.uploaded_bytes = summary.uploaded_bytes;
                    detail.task.total_bytes = summary.total_bytes;
                }
                if self.selected == Some(id) {
                    self.detail = detail.map(|detail| *detail);
                }
            }
            Message::Bt(id, state) => {
                if self.selected == Some(id) {
                    self.bt = state;
                }
            }
            Message::BrowserDownload(draft) => {
                if draft.reply.is_closed() {
                    return;
                }
                if self.loading || self.busy || window.has_active_dialog(cx) {
                    let _ = draft
                        .reply
                        .send(fluxion_browser::Response::error("app_busy"));
                    return;
                }
                self.open_form(FormKind::Create, window, cx);
                if let Some(form) = &self.form {
                    form.update(cx, |form, cx| {
                        form.inherit_browser(draft.download, window, cx)
                    });
                    self.browser_reply = Some(draft.reply);
                    cx.activate(true);
                    window.activate_window();
                }
            }
            Message::Created(id) => {
                if let Some(reply) = self.browser_reply.take() {
                    let _ = reply.send(fluxion_browser::Response::task("created", id));
                }
                self.form = None;
                window.close_dialog(cx);
                self.filter = Filter::All;
                self.settings_open = false;
                self.select(id, window, cx);
                self.send(Command::Refresh, cx);
            }
            Message::Acted(ids, action) => {
                let ids: HashSet<_> = ids.into_iter().collect();
                let old_size = self.preferences.trash.len();
                match action {
                    TaskAction::Trash => self.preferences.trash.extend(ids.iter().copied()),
                    TaskAction::Restore | TaskAction::Start | TaskAction::Delete(_) => {
                        self.preferences.trash.retain(|id| !ids.contains(id))
                    }
                    _ => (),
                }
                if old_size != self.preferences.trash.len() {
                    self.persist(cx);
                }
                if matches!(action, TaskAction::Delete(_)) {
                    self.store.tasks.retain(|task| !ids.contains(&task.id));
                    ids.iter().for_each(|id| self.store.clear_speed(id));
                }
                if matches!(
                    action,
                    TaskAction::Delete(_) | TaskAction::Trash | TaskAction::Restore
                ) {
                    self.checked.retain(|id| !ids.contains(id));
                    if self.selected.is_some_and(|id| ids.contains(&id)) {
                        self.selected = None;
                        self.detail = None;
                        self.bt = None;
                    }
                } else if let Some(id) = self.selected.filter(|id| ids.contains(id)) {
                    self.send(Command::Detail(id), cx);
                }
            }
            Message::Saved => {
                if self.form.is_some() {
                    self.form = None;
                    window.close_dialog(cx);
                }
                window.push_notification(self.tr("detail.limitsSaved"), cx);
            }
            Message::Preview(generation, result) => {
                if let Some(form) = &self.form {
                    form.update(cx, |form, cx| {
                        if form.resolving && form.preview_generation == generation {
                            form.resolving = false;
                            match result {
                                Ok(preview) => form.preview = Some(preview),
                                Err(error) => form.error = error,
                            }
                            cx.notify();
                        }
                    });
                }
            }
            Message::Error(error) => {
                self.loading = false;
                self.error = error.clone();
                if let Some(form) = self.form.as_ref().or(self.settings_form.as_ref()) {
                    form.update(cx, |form, cx| {
                        form.error = error;
                        form.busy = false;
                        cx.notify();
                    });
                }
            }
            Message::Finished => {
                self.busy = false;
                for form in [&self.form, &self.settings_form].into_iter().flatten() {
                    form.update(cx, |form, cx| {
                        form.busy = false;
                        cx.notify();
                    });
                }
            }
        }
        cx.notify();
    }
    fn visible(&self, cx: &App) -> Vec<Rc<TaskSummary>> {
        let search = self.search.read(cx).value().to_lowercase();
        let mut tasks = self
            .store
            .tasks
            .iter()
            .filter(|task| {
                self.filter.matches(task, &self.preferences.trash)
                    && (search.is_empty()
                        || task
                            .file_name
                            .as_deref()
                            .unwrap_or("")
                            .to_lowercase()
                            .contains(&search))
            })
            .cloned()
            .collect::<Vec<_>>();
        match self.sort {
            1 => tasks.sort_by(|a, b| a.file_name.cmp(&b.file_name)),
            2 => tasks.sort_by_key(|t| {
                std::cmp::Reverse(self.store.speeds.get(&t.id).copied().unwrap_or_default().0)
            }),
            _ => tasks.sort_by_key(|t| std::cmp::Reverse(t.created_at)),
        };
        tasks
    }
    fn select(&mut self, id: TaskId, window: &mut Window, cx: &mut Context<Self>) {
        if self.selected != Some(id) {
            self.detail = None;
            self.detail_limits = Default::default();
            self.bt = None;
            self.speed_marked = None;
        }
        self.selected = Some(id);
        self.preferences.detail_open = true;
        self.send(Command::Detail(id), cx);
        if self
            .store
            .tasks
            .iter()
            .any(|t| t.id == id && t.kind == DownloadKind::Bt)
        {
            self.send(Command::Bt(id), cx);
        }
        window.focus(&self.focus);
        cx.notify();
    }
    fn select_filter(&mut self, filter: Filter, cx: &mut Context<Self>) {
        self.filter = filter;
        self.settings_open = false;
        self.checked.clear();
        self.selection_mode = false;
        if let Some(id) = self.selected
            && !self
                .store
                .tasks
                .iter()
                .any(|t| t.id == id && filter.matches(t, &self.preferences.trash))
        {
            self.selected = None;
            self.detail = None;
            self.bt = None;
        }
        cx.notify();
    }
    fn act(
        &mut self,
        ids: Vec<TaskId>,
        action: TaskAction,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.busy || window.has_active_dialog(cx) {
            return;
        }
        let requested: HashSet<_> = ids.into_iter().collect();
        let ids: Vec<_> = self
            .store
            .tasks
            .iter()
            .filter(|t| {
                requested.contains(&t.id)
                    && match action {
                        TaskAction::Start => can_start(&t.state),
                        TaskAction::Pause => active(&t.state),
                        TaskAction::Stop => can_stop(&t.state),
                        TaskAction::Open | TaskAction::Reveal => t.state == TaskState::Completed,
                        _ => true,
                    }
            })
            .map(|t| t.id)
            .collect();
        if ids.is_empty() {
            return;
        }
        if matches!(
            action,
            TaskAction::Stop | TaskAction::Trash | TaskAction::Delete(_)
        ) {
            let label = self.tr(match action {
                TaskAction::Stop => "list.action.stop",
                TaskAction::Trash => "confirm.moveTrash",
                _ => "common.delete",
            });
            let message = self.tr(match action {
                TaskAction::Stop => "confirm.stopMessage",
                TaskAction::Trash => "confirm.trashMessage",
                _ => "confirm.deleteMessage",
            });
            let delete_label = self.tr("confirm.deleteFiles");
            let cancel = self.tr("common.cancel");
            let selection = self
                .tr("list.selected")
                .replace("{count}", &ids.len().to_string());
            let files = std::rc::Rc::new(std::cell::Cell::new(false));
            let view = cx.entity().downgrade();
            window.open_dialog(cx, move |dialog, _, _| {
                let checked = files.clone();
                let selected = files.clone();
                let view = view.clone();
                let ids = ids.clone();
                dialog
                    .title(div().text_size(px(17.)).child(label.clone()))
                    .child(
                        v_flex()
                            .gap_2()
                            .text_size(px(13.))
                            .child(div().font_medium().child(selection.clone()))
                            .child(message.clone())
                            .when(matches!(action, TaskAction::Delete(_)), |content| {
                                content.child(
                                    div().pt_2().child(
                                        Checkbox::new("delete-files")
                                            .text_size(px(13.))
                                            .label(delete_label.clone())
                                            .checked(files.get())
                                            .on_click(move |value, _, cx| {
                                                checked.set(*value);
                                                cx.refresh_windows();
                                            }),
                                    ),
                                )
                            }),
                    )
                    .confirm()
                    .button_props(
                        DialogButtonProps::default()
                            .ok_text(label.clone())
                            // Only the irreversible action wears the danger color.
                            .ok_variant(if matches!(action, TaskAction::Delete(_)) {
                                ButtonVariant::Danger
                            } else {
                                ButtonVariant::Primary
                            })
                            .cancel_text(cancel.clone()),
                    )
                    .overlay_closable(false)
                    .on_ok(move |_, _, cx| {
                        let _ = view.update(cx, |this, cx| {
                            if !this.busy {
                                this.busy = true;
                                this.send(
                                    Command::Act(
                                        ids.clone(),
                                        if matches!(action, TaskAction::Delete(_)) {
                                            TaskAction::Delete(selected.get())
                                        } else {
                                            action
                                        },
                                    ),
                                    cx,
                                );
                            }
                        });
                        true
                    })
            });
        } else {
            self.busy = true;
            self.error.clear();
            self.send(Command::Act(ids, action), cx);
        }
    }
    fn open_form(&mut self, kind: FormKind, window: &mut Window, cx: &mut Context<Self>) {
        if self.loading || self.busy || window.has_active_dialog(cx) {
            return;
        }
        let title = self.tr(if matches!(kind, FormKind::Create) {
            "new.title"
        } else {
            "detail.rateLimits"
        });
        let form = cx.new(|cx| Form::new(kind, self.preferences.locale.clone(), window, cx));
        if let Some(detail) = &self.detail
            && matches!(form.read(cx).kind, FormKind::Limits(_))
        {
            form.update(cx, |form, cx| {
                form.set(
                    "down",
                    limit_text(detail.task.limits.download_bytes_per_second),
                    window,
                    cx,
                );
                form.set(
                    "up",
                    limit_text(detail.task.limits.upload_bytes_per_second),
                    window,
                    cx,
                );
            });
        }
        self.form_subscription = Some(cx.subscribe_in(
            &form,
            window,
            |this, _, event, window, cx| this.form_event(event, window, cx),
        ));
        self.form = Some(form.clone());
        let weak = cx.entity().downgrade();
        let focus = form.clone();
        window.open_dialog(cx, move |dialog, _, cx| {
            dialog
                .title(div().text_size(px(17.)).child(title.clone()))
                .w(px(600.))
                .margin_top(px(60.))
                .keyboard(!form.read(cx).busy)
                .close_button(false)
                .overlay_closable(false)
                .child(form.clone())
                .on_close({
                    let weak = weak.clone();
                    move |_, _, cx| {
                        let _ = weak.update(cx, |this, cx| {
                            this.browser_reply.take();
                            this.form_subscription = None;
                            this.form = None;
                            cx.notify();
                        });
                    }
                })
        });
        focus.update(cx, |form, cx| form.focus(window, cx));
        cx.notify();
    }
    fn form_event(&mut self, event: &FormEvent, window: &mut Window, cx: &mut Context<Self>) {
        match event {
            FormEvent::Cancel => {
                self.browser_reply.take();
                self.form = None;
                window.close_dialog(cx);
            }
            FormEvent::Submit(command) => {
                if self
                    .browser_reply
                    .as_ref()
                    .is_some_and(|reply| reply.is_closed())
                {
                    if let Some(form) = &self.form {
                        form.update(cx, |form, cx| {
                            form.busy = false;
                            form.error = t(&form.locale, "native.browserDisconnected");
                            cx.notify();
                        });
                    }
                    return;
                }
                let command = match command.as_ref() {
                    Command::Create(input) => Command::Create(input.clone()),
                    Command::Settings(s) => Command::Settings(s.clone()),
                    Command::Limits(id, limits) => Command::Limits(*id, limits.clone()),
                    Command::Preview(g, s) => Command::Preview(*g, s.clone()),
                    _ => return,
                };
                if !matches!(command, Command::Preview(..)) {
                    self.busy = true;
                }
                self.send(command, cx);
            }
        }
    }
    fn open_settings(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.loading || window.has_active_dialog(cx) {
            return;
        }
        self.selection_mode = false;
        self.checked.clear();
        if self.settings_form.is_none() {
            let form = cx.new(|cx| {
                Form::new(
                    FormKind::Settings(self.settings.clone()),
                    self.preferences.locale.clone(),
                    window,
                    cx,
                )
            });
            self.subscriptions.push(cx.subscribe_in(
                &form,
                window,
                |this, _, event, window, cx| this.form_event(event, window, cx),
            ));
            self.settings_form = Some(form);
        }
        self.settings_open = true;
        cx.notify();
    }
    fn list_has_keyboard_focus(&self, window: &mut Window, cx: &mut App) -> bool {
        !self.settings_open && !window.has_active_dialog(cx) && !window.has_focused_input(cx)
    }
    fn move_selection(&mut self, direction: isize, window: &mut Window, cx: &mut Context<Self>) {
        let tasks = self.visible(cx);
        if tasks.is_empty() {
            return;
        }
        let index = self
            .selected
            .and_then(|id| tasks.iter().position(|t| t.id == id))
            .map(|i| (i as isize + direction).clamp(0, tasks.len() as isize - 1) as usize)
            .unwrap_or(0);
        self.select(tasks[index].id, window, cx);
        self.list_scroll.scroll_to_item(index, ScrollStrategy::Top);
    }
}

impl Render for Workspace {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let modal = Root::render_dialog_layer(window, cx);
        let notifications = Root::render_notification_layer(window, cx);
        let narrow = !wide_layout(window);
        self.detail_panel.set_open(
            self.preferences.detail_open && self.selected.is_some() && !self.settings_open,
        );
        let detail_progress = self.detail_panel.frame(window);
        let detail_visible = self.detail_panel.open || detail_progress > 0.;
        let detail_width = inspector_width(window);
        div()
            .id("workspace")
            .key_context("Downloads")
            .track_focus(&self.focus)
            .size_full()
            .font_family(".SystemUIFont")
            .text_size(px(14.))
            .text_color(cx.theme().foreground)
            .relative()
            .bg(cx.theme().sidebar)
            .on_action(cx.listener(|this, _: &crate::NewDownload, window, cx| {
                this.open_form(FormKind::Create, window, cx)
            }))
            .on_action(cx.listener(|this, _: &crate::Search, window, cx| {
                if !window.has_active_dialog(cx) {
                    this.settings_open = false;
                    cx.notify();
                    this.search.update(cx, |input, cx| input.focus(window, cx));
                }
            }))
            .on_action(
                cx.listener(|this, _: &crate::Settings, window, cx| this.open_settings(window, cx)),
            )
            .on_action(cx.listener(|this, _: &crate::ToggleDetail, _, cx| {
                this.preferences.detail_open = !this.preferences.detail_open;
                this.persist(cx);
            }))
            .on_action(cx.listener(|this, _: &crate::SelectAll, window, cx| {
                if !this.settings_open
                    && !window.has_active_dialog(cx)
                    && !window.has_focused_input(cx)
                {
                    this.checked = this.visible(cx).iter().map(|t| t.id).collect();
                    this.selection_mode = !this.checked.is_empty();
                    cx.notify();
                }
            }))
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| {
                if event.keystroke.key == "escape"
                    && this.selection_mode
                    && !window.has_active_dialog(cx)
                    && !window.has_focused_input(cx)
                {
                    this.selection_mode = false;
                    this.checked.clear();
                    cx.stop_propagation();
                    cx.notify();
                }
            }))
            .on_action(cx.listener(|this, _: &crate::Remove, window, cx| {
                if this.list_has_keyboard_focus(window, cx) {
                    let visible = this.visible(cx);
                    let ids = if this.selection_mode {
                        list::batch_targets(&visible, true, &this.checked)
                    } else {
                        visible
                            .iter()
                            .filter(|t| Some(t.id) == this.selected)
                            .map(|t| t.id)
                            .collect()
                    };
                    this.act(
                        ids,
                        if this.filter == Filter::Trash {
                            TaskAction::Delete(false)
                        } else {
                            TaskAction::Trash
                        },
                        window,
                        cx,
                    );
                }
            }))
            .on_action(cx.listener(|this, _: &crate::NextTask, window, cx| {
                if this.list_has_keyboard_focus(window, cx) {
                    this.move_selection(1, window, cx);
                }
            }))
            .on_action(cx.listener(|this, _: &crate::PreviousTask, window, cx| {
                if this.list_has_keyboard_focus(window, cx) {
                    this.move_selection(-1, window, cx);
                }
            }))
            .on_action(cx.listener(|this, _: &crate::ToggleTask, window, cx| {
                if this.list_has_keyboard_focus(window, cx)
                    && let Some(id) = this.selected
                    && let Some(task) = this.visible(cx).into_iter().find(|t| t.id == id)
                {
                    let action = if active(&task.state) {
                        TaskAction::Pause
                    } else {
                        TaskAction::Start
                    };
                    this.act(vec![id], action, window, cx);
                }
            }))
            .child(
                h_flex()
                    .size_full()
                    .items_start()
                    .child(self.sidebar(window, cx))
                    .child(
                        h_flex()
                            .h_full()
                            .min_w_0()
                            .flex_1()
                            .py_3()
                            .pr_3()
                            .gap_3()
                            .child(if self.settings_open {
                                self.settings_pane(window, cx)
                            } else {
                                h_flex()
                                    .h_full()
                                    .min_w_0()
                                    .flex_1()
                                    .child(self.task_list(detail_progress, window, cx))
                                    .when(detail_visible && !narrow, |v| {
                                        v.child(
                                            div()
                                                .h_full()
                                                .w((detail_width + px(12.)) * detail_progress)
                                                .flex_shrink_0()
                                                .overflow_hidden()
                                                .child(
                                                    h_flex()
                                                        .h_full()
                                                        .w(detail_width + px(12.))
                                                        .pl_3()
                                                        .child(self.detail_pane(window, cx)),
                                                ),
                                        )
                                    })
                                    .into_any_element()
                            }),
                    ),
            )
            .when(narrow && !self.settings_open && detail_visible, |v| {
                v.child(
                    div()
                        .occlude()
                        .absolute()
                        .top_3()
                        .bottom_3()
                        .right_3()
                        .w(detail_width * detail_progress)
                        .overflow_hidden()
                        .rounded(px(PANE_RADIUS))
                        .bg(cx.theme().background)
                        .shadow_xl()
                        .child(
                            h_flex()
                                .h_full()
                                .w(detail_width)
                                .child(self.detail_pane(window, cx)),
                        ),
                )
            })
            .when(!self.error.is_empty() && self.form.is_none(), |v| {
                v.child(
                    h_flex()
                        .occlude()
                        .absolute()
                        .bottom_6()
                        .left(px(SIDEBAR_WIDTH + 24.))
                        .right(px(36.))
                        .justify_center()
                        .child(
                            h_flex()
                                .max_w(px(620.))
                                .gap_3()
                                .pl_4()
                                .pr_2()
                                .py_2()
                                .rounded(px(12.))
                                .bg(cx.theme().popover)
                                .border_1()
                                .border_color(cx.theme().danger.opacity(0.4))
                                .shadow_xl()
                                .child(
                                    icon_view("triangle-alert")
                                        .size(px(18.))
                                        .flex_shrink_0()
                                        .text_color(cx.theme().danger),
                                )
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w_0()
                                        .text_size(px(13.))
                                        .child(self.error.clone()),
                                )
                                .child(
                                    self.icon_button("dismiss", "close", "common.dismiss")
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.error.clear();
                                            cx.notify();
                                        })),
                                ),
                        ),
                )
            })
            .children(modal)
            .children(notifications)
    }
}

const SIDEBAR_WIDTH: f32 = 208.;
const PANE_GAP: f32 = 12.;
const PANE_RADIUS: f32 = 14.;

/// Below this width the inspector covers the list instead of sharing the row.
fn wide_layout(window: &Window) -> bool {
    window.viewport_size().width >= px(1020.)
}
fn content_width(window: &Window) -> Pixels {
    window.viewport_size().width - px(SIDEBAR_WIDTH + PANE_GAP)
}
/// The list grows with the window, then leaves the extra room to the inspector.
fn list_width(window: &Window) -> Pixels {
    (content_width(window) * 0.4).clamp(px(384.), px(480.))
}
fn inspector_width(window: &Window) -> Pixels {
    content_width(window)
        - if wide_layout(window) {
            list_width(window) + px(PANE_GAP)
        } else {
            px(0.)
        }
}

// Large surfaces are separated by space and tone. A hairline keeps the edge
// crisp on both the light canvas and the near-black dark one.
fn pane(cx: &App) -> Div {
    v_flex()
        .h_full()
        .min_w_0()
        .rounded(px(PANE_RADIUS))
        .border_1()
        .border_color(cx.theme().border.opacity(0.7))
        .overflow_hidden()
        .bg(cx.theme().background)
}

fn icon_view(name: &str) -> Icon {
    Icon::default()
        .path(SharedString::from(format!("icons/{name}.svg")))
        .size(px(20.))
}
fn file_icon(name: &str) -> &'static str {
    match name
        .rsplit('.')
        .next()
        .unwrap_or("")
        .to_lowercase()
        .as_str()
    {
        "zip" | "dmg" | "tar" | "gz" | "iso" | "7z" => "file-archive",
        "mp4" | "mov" | "mkv" => "file-video",
        "mp3" | "wav" | "flac" => "file-audio",
        "png" | "jpg" | "webp" => "file-image",
        _ => "file",
    }
}
/// Transfers in progress carry the accent, finished ones settle to green.
fn state_color(state: &TaskState, cx: &App) -> Hsla {
    match state {
        TaskState::Downloading | TaskState::Resolving | TaskState::Verifying => cx.theme().primary,
        TaskState::Completed | TaskState::Seeding => cx.theme().success,
        TaskState::Failed => cx.theme().danger,
        TaskState::Queued | TaskState::Paused | TaskState::Stopped => cx.theme().muted_foreground,
    }
}
fn state_text(state: &TaskState, cx: &App) -> Hsla {
    let color = state_color(state, cx);
    if color == cx.theme().primary {
        cx.theme().link
    } else {
        color
    }
}
/// Finished and failed tasks differ by shape as well as by color.
fn state_icon(state: &TaskState) -> Option<&'static str> {
    match state {
        TaskState::Completed => Some("circle-check"),
        TaskState::Failed => Some("triangle-alert"),
        _ => None,
    }
}
fn metric(label: String, value: String, cx: &App) -> Div {
    v_flex()
        .flex_1()
        .min_w_0()
        .gap(px(4.))
        .child(hint(label, cx))
        .child(
            div()
                .text_size(px(15.))
                .font_medium()
                .tabular()
                .whitespace_nowrap()
                .child(value),
        )
}
fn empty(icon: &str, title: String, copy: String, cx: &App) -> Div {
    v_flex()
        .flex_1()
        .size_full()
        .items_center()
        .justify_center()
        .px_8()
        .gap_2()
        .child(
            h_flex()
                .size(px(52.))
                .mb_2()
                .justify_center()
                .rounded_full()
                .bg(cx.theme().secondary)
                .child(
                    icon_view(icon)
                        .size(px(24.))
                        .text_color(cx.theme().muted_foreground),
                ),
        )
        .child(
            div()
                .text_size(px(15.))
                .font_semibold()
                .text_center()
                .child(title),
        )
        .child(
            div()
                .text_size(px(13.))
                .text_center()
                .text_color(cx.theme().muted_foreground)
                .max_w(px(340.))
                .child(copy),
        )
}

#[cfg(test)]
mod tests {
    use super::{Backend, Message, Preferences, Root, SettingsSnapshot, Workspace};
    use gpui::{AppContext, WindowOptions};
    use gpui_component::WindowExt;
    #[gpui::test]
    fn browser_download_uses_the_existing_form_and_waits_for_creation(
        cx: &mut gpui::TestAppContext,
    ) {
        use crate::{backend::Command, form::FormEvent};
        use fluxion_browser::{Download, Header, IncomingDownload};
        use fluxion_core::{SECRET_HTTP_SOURCE_URL, TaskKind};
        cx.update(|cx| {
            gpui_component::init(cx);
            crate::apply_theme("dark", None, cx);
        });
        let (commands, rx) = async_channel::bounded(32);
        let (tx, messages) = async_channel::bounded(32);
        let (_done, stopped) = async_channel::bounded(1);
        let mut workspace = None;
        let window = cx.add_window(|window, cx| {
            let view = cx.new(|cx| {
                Workspace::new(
                    Backend {
                        commands,
                        messages,
                        stopped,
                    },
                    Preferences::default(),
                    window,
                    cx,
                )
            });
            workspace = Some(view.clone());
            Root::new(view, window, cx)
        });
        let view = workspace.unwrap();
        tx.try_send(Message::Snapshot(vec![], Default::default()))
            .unwrap();
        cx.run_until_parked();
        let download = Download {
            url: "https://example.test/archive?opaque=private-url".into(),
            filename: Some("browser.zip".into()),
            headers: vec![
                Header {
                    name: "cookie".into(),
                    value: "sid=private-cookie".into(),
                },
                Header {
                    name: "authorization".into(),
                    value: "Bearer private-auth".into(),
                },
                Header {
                    name: "referer".into(),
                    value: "https://example.test/?opaque=private-referrer".into(),
                },
            ],
        };
        let (reply, mut decision) = tokio::sync::oneshot::channel();
        tx.try_send(Message::BrowserDownload(IncomingDownload {
            download: download.clone(),
            reply,
        }))
        .unwrap();
        cx.run_until_parked();
        let form = view.read_with(cx, |view, _| view.form.clone().expect("Add Task form"));
        assert!(matches!(
            decision.try_recv(),
            Err(tokio::sync::oneshot::error::TryRecvError::Empty)
        ));
        while let Ok(command) = rx.try_recv() {
            assert!(
                !matches!(command, Command::Create(_) | Command::Act(..)),
                "Receiving IPC must not create/start a task"
            );
        }
        let (busy_reply, mut busy_decision) = tokio::sync::oneshot::channel();
        tx.try_send(Message::BrowserDownload(IncomingDownload {
            download: download.clone(),
            reply: busy_reply,
        }))
        .unwrap();
        cx.run_until_parked();
        assert_eq!(busy_decision.try_recv().unwrap().status, "app_busy");
        window
            .update(cx, |_, window, cx| {
                form.update(cx, |form, cx| {
                    assert_eq!(
                        form.inputs["cookie"].read(cx).value().as_str(),
                        "sid=private-cookie"
                    );
                    assert!(
                        form.inputs["headers"]
                            .read(cx)
                            .value()
                            .contains("private-auth")
                    );
                    form.set("directory", "/tmp/chosen-downloads", window, cx);
                    form.set("filename", "用户选择.zip", window, cx);
                    form.set("connections", "4", window, cx);
                });
                let command = form.read(cx).command(cx).unwrap();
                view.update(cx, |view, cx| {
                    view.form_event(&FormEvent::Submit(Box::new(command)), window, cx)
                });
            })
            .unwrap();
        let Command::Create(input) = rx.try_recv().expect("ordinary Create command") else {
            panic!("expected Create");
        };
        assert_eq!(input.save_dir.to_str(), Some("/tmp/chosen-downloads"));
        assert_eq!(input.file_name.as_deref(), Some("用户选择.zip"));
        assert_eq!(
            input.credentials.extra[SECRET_HTTP_SOURCE_URL],
            download.url
        );
        assert_eq!(input.credentials.headers.len(), 3);
        let TaskKind::Http(config) = &input.kind else {
            panic!("expected HTTP");
        };
        assert_eq!(config.max_connections, Some(4));
        assert_eq!(config.redirect_limit, 0);
        assert!(
            !serde_json::to_string(&input.kind)
                .unwrap()
                .contains("private-")
        );
        assert!(matches!(
            decision.try_recv(),
            Err(tokio::sync::oneshot::error::TryRecvError::Empty)
        ));
        let id = uuid::Uuid::new_v4();
        tx.try_send(Message::Created(id)).unwrap();
        tx.try_send(Message::Finished).unwrap();
        cx.run_until_parked();
        assert_eq!(decision.try_recv().unwrap().task_id, Some(id));
        assert!(view.read_with(cx, |view, _| view.form.is_none()));
        while let Ok(command) = rx.try_recv() {
            assert!(
                !matches!(command, Command::Act(..)),
                "Normal creation must not auto-start"
            );
        }
        let (reply, mut cancelled) = tokio::sync::oneshot::channel();
        tx.try_send(Message::BrowserDownload(IncomingDownload {
            download,
            reply,
        }))
        .unwrap();
        cx.run_until_parked();
        let cancel_view = view.clone();
        window
            .update(cx, |_, window, cx| {
                window.defer(cx, move |window, cx| {
                    cancel_view.update(cx, |view, cx| {
                        view.form_event(&FormEvent::Cancel, window, cx)
                    });
                })
            })
            .unwrap();
        cx.run_until_parked();
        assert!(matches!(
            cancelled.try_recv(),
            Err(tokio::sync::oneshot::error::TryRecvError::Closed)
        ));
        assert!(rx.try_recv().is_err(), "Cancel must not create any task");
    }
    #[gpui::test]
    fn snapshot_queued_before_window_creation_is_applied(cx: &mut gpui::TestAppContext) {
        cx.update(|cx| {
            gpui_component::init(cx);
            crate::apply_theme("dark", None, cx);
        });
        let (commands, _rx) = async_channel::bounded(32);
        let (tx, messages) = async_channel::bounded(32);
        let (_done, stopped) = async_channel::bounded(1);
        tx.try_send(Message::Snapshot(vec![], SettingsSnapshot::default()))
            .unwrap();
        let mut workspace = None;
        cx.add_window(|window, cx| {
            let view = cx.new(|cx| {
                Workspace::new(
                    Backend {
                        commands,
                        messages,
                        stopped,
                    },
                    Preferences::default(),
                    window,
                    cx,
                )
            });
            workspace = Some(view.clone());
            Root::new(view, window, cx)
        });
        cx.run_until_parked();
        workspace.unwrap().update(cx, |view, _| {
            assert!(
                !view.loading,
                "A snapshot queued before the first draw must not be dropped"
            )
        });
        drop(tx);
        cx.run_until_parked();
    }
    #[gpui::test]
    fn live_events_update_list_speed_and_filters_without_refresh(cx: &mut gpui::TestAppContext) {
        use crate::{backend::Command, model::Filter};
        use fluxion_core::{CoreEvent, TaskProgress, TaskSpeed, TaskState};
        cx.update(|cx| {
            gpui_component::init(cx);
            crate::apply_theme("light", None, cx);
        });
        let (commands, rx) = async_channel::bounded(32);
        let (tx, messages) = async_channel::bounded(32);
        let (_done, stopped) = async_channel::bounded(1);
        let mut workspace = None;
        cx.add_window(|window, cx| {
            let view = cx.new(|cx| {
                Workspace::new(
                    Backend {
                        commands,
                        messages,
                        stopped,
                    },
                    Preferences {
                        auto_check_updates: false,
                        ..Default::default()
                    },
                    window,
                    cx,
                )
            });
            workspace = Some(view.clone());
            Root::new(view, window, cx)
        });
        let view = workspace.unwrap();
        tx.try_send(Message::Snapshot(vec![], SettingsSnapshot::default()))
            .unwrap();
        cx.run_until_parked();
        let task = crate::tests::task(TaskState::Queued);
        let id = task.id;
        tx.try_send(Message::Event(CoreEvent::TaskCreated(task)))
            .unwrap();
        tx.try_send(Message::Event(CoreEvent::TaskStateChanged {
            task_id: id,
            state: TaskState::Downloading,
        }))
        .unwrap();
        tx.try_send(Message::Event(CoreEvent::TaskProgress(TaskProgress {
            task_id: id,
            downloaded_bytes: 400,
            uploaded_bytes: 0,
            total_bytes: Some(1000),
        })))
        .unwrap();
        tx.try_send(Message::Event(CoreEvent::TaskSpeed(TaskSpeed {
            task_id: id,
            download_bytes_per_second: 200,
            upload_bytes_per_second: 0,
        })))
        .unwrap();
        cx.run_until_parked();
        view.update(cx, |view, cx| {
            assert!(!view.loading);
            view.filter = Filter::Active;
            assert_eq!(view.visible(cx).len(), 1);
            assert_eq!(view.store.tasks[0].downloaded_bytes, 400);
            assert_eq!(view.store.speeds[&id], (200, 0));
        });
        tx.try_send(Message::Event(CoreEvent::TaskCompleted {
            task_id: id,
            file_path: "/tmp/fixture.bin".into(),
        }))
        .unwrap();
        cx.run_until_parked();
        view.update(cx, |view, cx| {
            assert!(
                view.visible(cx).is_empty(),
                "completed tasks must leave the active filter automatically"
            );
            view.filter = Filter::Completed;
            assert_eq!(view.visible(cx).len(), 1);
            assert_eq!(view.store.tasks[0].downloaded_bytes, 1000);
            assert!(!view.store.speeds.contains_key(&id));
        });
        while let Ok(command) = rx.try_recv() {
            assert!(
                !matches!(command, Command::Refresh),
                "live events must not require a manual snapshot"
            );
        }
        drop(tx);
        cx.run_until_parked();
    }
    #[gpui::test]
    fn keyboard_actions_only_reach_visible_downloads(cx: &mut gpui::TestAppContext) {
        use crate::{
            Remove, ToggleTask,
            backend::{Action, Command},
        };
        let (commands, rx) = async_channel::bounded(8);
        let (tx, messages) = async_channel::bounded(8);
        let (_done, stopped) = async_channel::bounded(1);
        cx.update(gpui_component::init);
        let mut selected = crate::tests::task(fluxion_core::TaskState::Queued);
        selected.file_name = Some("fixture.zip".into());
        let id = selected.id;
        tx.try_send(Message::Snapshot(vec![selected], Default::default()))
            .unwrap();
        let mut workspace = None;
        let window = cx.add_window(|window, cx| {
            let view = cx.new(|cx| {
                Workspace::new(
                    Backend {
                        commands,
                        messages,
                        stopped,
                    },
                    Preferences {
                        auto_check_updates: false,
                        ..Default::default()
                    },
                    window,
                    cx,
                )
            });
            workspace = Some(view.clone());
            Root::new(view, window, cx)
        });
        let window: gpui::AnyWindowHandle = window.into();
        let view = workspace.unwrap();
        cx.run_until_parked();
        window
            .update(cx, |_, window, cx| {
                view.update(cx, |this, cx| {
                    this.selected = Some(id);
                    this.checked.insert(id);
                    this.selection_mode = true;
                    this.search
                        .update(cx, |input, cx| input.set_value("absent", window, cx));
                    window.focus(&this.focus);
                });
                window.dispatch_action(Box::new(Remove), cx);
            })
            .unwrap();
        cx.run_until_parked();
        window
            .update(cx, |_, window, cx| {
                assert!(
                    !window.has_active_dialog(cx),
                    "Hidden selections cannot be deleted"
                );
                view.update(cx, |this, cx| {
                    this.search
                        .update(cx, |input, cx| input.set_value("", window, cx));
                    this.open_settings(window, cx);
                });
                window.dispatch_action(Box::new(ToggleTask), cx);
            })
            .unwrap();
        cx.run_until_parked();
        assert!(
            rx.try_recv().is_err(),
            "Settings must not start the selected download"
        );
        window
            .update(cx, |_, window, cx| {
                view.update(cx, |this, cx| {
                    this.select_filter(super::Filter::All, cx);
                    window.focus(&this.focus);
                });
                window.dispatch_action(Box::new(ToggleTask), cx);
            })
            .unwrap();
        cx.run_until_parked();
        assert!(matches!(rx.try_recv(), Ok(Command::Act(ids, Action::Start)) if ids == [id]));
    }

    #[gpui::test]
    fn root_dialog_changes_redraw_workspace(cx: &mut gpui::TestAppContext) {
        use std::{cell::Cell, rc::Rc};
        cx.update(|cx| {
            gpui_component::init(cx);
            crate::apply_theme("dark", None, cx);
        });
        let (commands, _rx) = async_channel::bounded(32);
        let (_tx, messages) = async_channel::bounded(32);
        let (_done, stopped) = async_channel::bounded(1);
        let mut workspace = None;
        let window = cx.update(|cx| {
            cx.open_window(WindowOptions::default(), |window, cx| {
                let view = cx.new(|cx| {
                    Workspace::new(
                        Backend {
                            commands,
                            messages,
                            stopped,
                        },
                        Preferences::default(),
                        window,
                        cx,
                    )
                });
                workspace = Some(view.clone());
                let root = cx.new(|cx| Root::new(view.clone(), window, cx));
                view.update(cx, |view, cx| view.observe_root(&root, cx));
                root
            })
            .unwrap()
        });
        cx.run_until_parked();
        let redraws = Rc::new(Cell::new(0));
        let count = redraws.clone();
        let _subscription = cx.update(|cx| {
            cx.observe(workspace.as_ref().unwrap(), move |_, _| {
                count.set(count.get() + 1)
            })
        });
        window
            .update(cx, |_, window, cx| {
                window.defer(cx, |window, cx| {
                    window.open_dialog(cx, |dialog, _, _| dialog.title("Confirm"));
                });
            })
            .unwrap();
        cx.run_until_parked();
        let opened = redraws.get();
        assert!(
            opened > 0,
            "Opening a root dialog must invalidate the workspace layer"
        );
        window
            .update(cx, |_, window, cx| {
                window.defer(cx, |window, cx| window.close_dialog(cx));
            })
            .unwrap();
        cx.run_until_parked();
        assert!(
            redraws.get() > opened,
            "Closing a root dialog must remove the workspace overlay"
        );
    }
    #[cfg(not(feature = "app-store"))]
    #[gpui::test]
    fn startup_checks_once_and_manual_checks_remain_available(cx: &mut gpui::TestAppContext) {
        use super::{Channel, Command};
        cx.update(gpui_component::init);
        for channel in [Channel::Stable, Channel::Beta] {
            let (commands, rx) = async_channel::bounded(32);
            let (_tx, messages) = async_channel::bounded(32);
            let (_done, stopped) = async_channel::bounded(1);
            let mut view = None;
            let _window = cx.add_window(|window, cx| {
                let workspace = cx.new(|cx| {
                    Workspace::new(
                        Backend {
                            commands,
                            messages,
                            stopped,
                        },
                        Preferences {
                            update_channel: channel,
                            auto_check_updates: true,
                            ..Default::default()
                        },
                        window,
                        cx,
                    )
                });
                view = Some(workspace.clone());
                Root::new(workspace, window, cx)
            });
            cx.run_until_parked();
            assert!(matches!(
                rx.try_recv().unwrap(),
                Command::CheckUpdate(selected, false) if selected == channel
            ));
            cx.executor()
                .advance_clock(std::time::Duration::from_secs(24 * 60 * 60));
            cx.run_until_parked();
            assert!(rx.try_recv().is_err(), "startup checks must not repeat");
            view.unwrap().update(cx, |view, cx| {
                view.preferences.auto_check_updates = false;
                view.check_for_updates(true, cx);
            });
            assert!(matches!(
                rx.try_recv().unwrap(),
                Command::CheckUpdate(selected, true) if selected == channel
            ));
            assert!(rx.try_recv().is_err());
        }
    }
    #[cfg(not(feature = "app-store"))]
    #[gpui::test]
    fn channel_switch_ignores_stale_results_and_checks_do_not_repeat(
        cx: &mut gpui::TestAppContext,
    ) {
        use super::{Channel, Command, UpdateStatus};
        cx.update(|cx| {
            gpui_component::init(cx);
            crate::apply_theme("dark", None, cx);
        });
        let (commands, rx) = async_channel::bounded(32);
        let (_tx, messages) = async_channel::bounded(32);
        let (_done, stopped) = async_channel::bounded(1);
        let mut view = None;
        let window = cx.add_window(|window, cx| {
            let workspace = cx.new(|cx| {
                Workspace::new(
                    Backend {
                        commands,
                        messages,
                        stopped,
                    },
                    Preferences {
                        update_channel: Channel::Stable,
                        auto_check_updates: false,
                        ..Default::default()
                    },
                    window,
                    cx,
                )
            });
            view = Some(workspace.clone());
            Root::new(workspace, window, cx)
        });
        cx.run_until_parked();
        assert!(
            rx.try_recv().is_err(),
            "disabled automatic checks must not contact a server on launch"
        );
        let view = view.unwrap();
        window
            .update(cx, |_, window, cx| {
                view.update(cx, |view, cx| {
                    view.change_update_channel(Channel::Beta, cx);
                    view.receive(
                        Message::UpdateChecked(Channel::Stable, true, Ok(None)),
                        window,
                        cx,
                    );
                    assert!(matches!(view.update_status, UpdateStatus::Checking));
                    view.receive(
                        Message::UpdateChecked(Channel::Beta, true, Ok(None)),
                        window,
                        cx,
                    );
                    assert!(matches!(view.update_status, UpdateStatus::Current));
                    view.preferences.auto_check_updates = true;
                })
            })
            .unwrap();
        assert!(matches!(rx.try_recv().unwrap(), Command::Preferences(_)));
        assert!(matches!(
            rx.try_recv().unwrap(),
            Command::CheckUpdate(Channel::Beta, true)
        ));
        cx.executor()
            .advance_clock(std::time::Duration::from_secs(24 * 60 * 60));
        cx.run_until_parked();
        assert!(
            rx.try_recv().is_err(),
            "leaving the app running must not schedule update checks"
        );
        // Exercise the settings composition with real GPUI layout, including
        // narrow windows and long localized controls. This is not a screenshot test.
        let visual = gpui::VisualTestContext::from_window(*window, cx);
        for width in [760., 1180.] {
            visual.simulate_resize(gpui::size(gpui::px(width), gpui::px(760.)));
            for appearance in ["light", "dark"] {
                for locale in ["en", "zh-CN", "ja", "ko"] {
                    window
                        .update(cx, |_, window, cx| {
                            let view = view.clone();
                            window.defer(cx, move |window, cx| {
                                crate::apply_theme(appearance, Some(window), cx);
                                view.update(cx, |view, cx| {
                                    view.preferences.locale = locale.into();
                                    view.open_settings(window, cx);
                                    view.update = Some(crate::updater::Release {
                                        version: "1.1.0-beta.1".into(),
                                        channel: Some(Channel::Beta),
                                        notes: "Release notes".into(),
                                        platforms: Default::default(),
                                    });
                                    view.update_status = UpdateStatus::Available;
                                });
                            });
                        })
                        .unwrap();
                    cx.run_until_parked();
                }
            }
        }
    }
}
