use super::*;
use crate::speed::SpeedChart;
use crate::tooltip::HoverTooltip;
use crate::ui_style::{card, control, key_hint, progress_bar, scroll_mask};
use gpui_component::menu::{DropdownMenu, PopupMenuItem};

const LIST_CONTENT_INSET: f32 = 24.;
const LIST_HEADER_HEIGHT: f32 = 60.;
const LIST_SEARCH_HEIGHT: f32 = 34.;
const LIST_BATCH_HEIGHT: f32 = 52.;
/// Wide rows have room for the remaining time next to the speed.
const LIST_ROW_ETA_WIDTH: f32 = 460.;
/// Short windows keep navigation visible and drop the speed chart first.
const SIDEBAR_CHART_HEIGHT: f32 = 600.;

fn ellipsize_task_name(name: &str, width: Pixels, cx: &App) -> SharedString {
    let mut name_font = font(".SystemUIFont");
    name_font.weight = FontWeight::MEDIUM;
    cx.text_system()
        .line_wrapper(name_font, px(14.))
        .truncate_line(
            name.to_owned().into(),
            width.max(px(0.)),
            "…",
            &mut Vec::new(),
        )
}

/// One name per list, shared by the sidebar entry and the list title.
fn filter_label(filter: Filter) -> &'static str {
    match filter {
        Filter::All => "nav.downloads",
        Filter::Active => "list.filter.active",
        Filter::Completed => "list.filter.completed",
        Filter::Failed => "list.filter.failed",
        Filter::Paused => "state.Paused",
        Filter::Trash => "nav.trash",
    }
}

pub(super) fn batch_targets(
    tasks: &[Rc<TaskSummary>],
    selection_mode: bool,
    checked: &BTreeSet<TaskId>,
) -> Vec<TaskId> {
    tasks
        .iter()
        .filter(|task| !selection_mode || checked.contains(&task.id))
        .map(|task| task.id)
        .collect()
}

impl Workspace {
    pub(super) fn icon_button(
        &self,
        id: &'static str,
        icon: &str,
        label: &str,
    ) -> HoverTooltip<Button> {
        // Button::icon scales icons down with the button size. An explicit child
        // keeps a 20 px glyph inside a consistent 36 px interaction target.
        Button::new(id)
            .ghost()
            .size(px(36.))
            .p_0()
            .child(icon_view(icon))
            .hover_tooltip(id, self.tr(label))
    }
    /// A task that ended before its name was known is not still resolving.
    pub(super) fn task_name(&self, name: Option<&str>, state: &TaskState) -> String {
        name.map(str::to_owned).unwrap_or_else(|| {
            self.tr(if matches!(state, TaskState::Failed | TaskState::Stopped) {
                "native.untitled"
            } else {
                "new.resolving"
            })
        })
    }
    pub(super) fn action_button(&self, id: &'static str, icon: &str, label: &str) -> Button {
        control(id).h(px(32.)).child(
            h_flex()
                .gap_2()
                .text_size(px(13.))
                .child(icon_view(icon).size(px(16.)))
                .child(self.tr(label)),
        )
    }
    fn nav(
        &self,
        id: &'static str,
        icon: &str,
        label: &str,
        count: usize,
        selected: bool,
        cx: &App,
    ) -> Stateful<Div> {
        let (background, hover) = if selected {
            (cx.theme().sidebar_accent, cx.theme().sidebar_accent)
        } else {
            (
                transparent_black(),
                cx.theme()
                    .foreground
                    .opacity(if cx.theme().is_dark() { 0.07 } else { 0.05 }),
            )
        };
        let text = if selected {
            cx.theme().foreground
        } else {
            cx.theme().muted_foreground
        };
        h_flex()
            .id(id)
            .h(px(32.))
            .px(px(10.))
            .gap_2p5()
            .rounded(px(8.))
            .cursor_pointer()
            .bg(background)
            .hover(move |v| v.bg(hover))
            .child(icon_view(icon).size(px(17.)).text_color(if selected {
                cx.theme().primary
            } else {
                text
            }))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_size(px(13.))
                    .when(selected, |label| label.font_medium())
                    .text_color(text)
                    .child(self.tr(label)),
            )
            .when(count > 0, |row| {
                row.child(
                    div()
                        .text_xs()
                        .tabular()
                        .text_color(text)
                        .child(count.to_string()),
                )
            })
    }
    pub(super) fn sidebar(&self, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        let count = |filter: Filter| {
            self.store
                .tasks
                .iter()
                .filter(|t| filter.matches(t, &self.preferences.trash))
                .count()
        };
        let link = |id: &'static str, icon: &str, filter: Filter, cx: &mut Context<Self>| {
            self.nav(
                id,
                icon,
                filter_label(filter),
                count(filter),
                !self.settings_open && self.filter == filter,
                cx,
            )
            .on_click(cx.listener(move |this, _, _, cx| this.select_filter(filter, cx)))
        };
        let mut library = v_flex().px_3().gap(px(2.)).child(
            div()
                .px(px(10.))
                .pb_2()
                .text_xs()
                .font_medium()
                .text_color(cx.theme().muted_foreground)
                .child(self.tr("native.library")),
        );
        for (id, icon, filter) in [
            ("nav-downloads", "inbox", Filter::All),
            ("nav-active", "arrow-down-to-line", Filter::Active),
            ("nav-completed", "circle-check", Filter::Completed),
            ("nav-paused", "pause", Filter::Paused),
            ("nav-failed", "triangle-alert", Filter::Failed),
        ] {
            library = library.child(link(id, icon, filter, cx));
        }
        library = library
            .child(div().h(px(1.)).mx(px(10.)).my(px(6.)).bg(cx.theme().border))
            .child(link("nav-trash", "trash-2", Filter::Trash, cx));
        v_flex()
            .w(px(SIDEBAR_WIDTH))
            .h_full()
            .flex_shrink_0()
            .child(
                div()
                    .w_full()
                    .h(px(62.))
                    .flex_shrink_0()
                    .window_control_area(WindowControlArea::Drag)
                    .child(
                        h_flex()
                            .h(px(50.))
                            .pl(px(92.))
                            .child(div().text_size(px(14.)).font_semibold().child("Fluxion")),
                    ),
            )
            .child(library)
            .child(div().flex_1())
            .when(self.update.is_some(), |view| {
                view.child(
                    h_flex()
                        .id("available-update")
                        .mx_3()
                        .mb_2()
                        .h(px(34.))
                        .px(px(10.))
                        .gap_2()
                        .rounded(px(8.))
                        .cursor_pointer()
                        .bg(cx.theme().sidebar_accent)
                        .hover(|v| v.opacity(0.85))
                        .text_size(px(13.))
                        .font_medium()
                        .child(
                            icon_view("arrow-down-to-line")
                                .size(px(16.))
                                .text_color(cx.theme().primary),
                        )
                        .child(div().flex_1().min_w_0().truncate().child(self.tr(
                            if self.update_prepared.is_some() {
                                "native.restartUpdate"
                            } else {
                                "native.updateAvailable"
                            },
                        )))
                        .on_click(
                            cx.listener(|this, _, window, cx| this.open_settings(window, cx)),
                        ),
                )
            })
            .child(self.transfer_meter(
                window.viewport_size().height >= px(SIDEBAR_CHART_HEIGHT),
                cx,
            ))
            .child(
                div().px_3().pb_3().child(
                    self.nav(
                        "settings",
                        "settings-2",
                        "nav.settings",
                        0,
                        self.settings_open,
                        cx,
                    )
                    .on_click(cx.listener(|this, _, window, cx| this.open_settings(window, cx))),
                ),
            )
            .into_any_element()
    }
    fn transfer_meter(&self, chart: bool, cx: &App) -> Div {
        let (down, up) = self.store.total_speed();
        // Follow task state, not speed, so a stalled second keeps the chart.
        let transferring = self.store.tasks.iter().any(|task| active(&task.state));
        let reading = |label: &str, value: u64, icon: &str, prominent: bool| {
            h_flex()
                .gap_1p5()
                .child(
                    icon_view(icon)
                        .size(px(14.))
                        .text_color(if value > 0 && prominent {
                            cx.theme().primary
                        } else {
                            cx.theme().muted_foreground
                        }),
                )
                .child(div().flex_1().child(hint(self.tr(label), cx)))
                .child(
                    div()
                        .tabular()
                        .whitespace_nowrap()
                        .text_size(px(if prominent { 15. } else { 12. }))
                        .when(prominent, |value| value.font_semibold())
                        .when(!prominent, |value| {
                            value.text_color(cx.theme().muted_foreground)
                        })
                        .child(speed(value)),
                )
        };
        card(cx)
            .w_auto()
            .mx_3()
            .mb_2()
            .p_3()
            .gap_2()
            .bg(cx.theme().background.opacity(0.8))
            .child(reading("nav.down", down, "arrow-down", true))
            .when(chart && transferring, |view| {
                view.child(
                    div().w_full().h(px(40.)).child(
                        SpeedChart {
                            samples: self.store.total_history.samples(),
                            color: cx.theme().primary,
                            surface: cx.theme().background,
                            guide: cx.theme().border,
                            marked: None,
                            live: true,
                        }
                        .render(),
                    ),
                )
            })
            .child(reading("nav.up", up, "arrow-up", false))
    }
    pub(super) fn row(
        &self,
        task: &TaskSummary,
        pane_width: Pixels,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let id = task.id;
        let selected = self.selected == Some(id);
        let checked = self.checked.contains(&id);
        let highlighted = selected || checked;
        let color = state_color(&task.state, cx);
        let rate = self.store.speeds.get(&id).copied().unwrap_or_default();
        let progress = percent(task.downloaded_bytes, task.total_bytes);
        let completed = task.state == TaskState::Completed;
        let failed = task.state == TaskState::Failed;
        let name = self.task_name(task.file_name.as_deref(), &task.state);
        let file_glyph = file_icon(&name);
        // Reserve both row insets, the action, icon and gaps before shaping.
        // GPUI's flex text can otherwise be clipped before ellipsis is measured.
        let name_width = (pane_width
            - px(50. + 32. + 12. + 20. + 8.)
            - if self.selection_mode { px(36.) } else { px(0.) })
        .max(px(0.));
        let visible_name = ellipsize_task_name(&name, name_width, cx);
        let (primary, icon, action_label) = if active(&task.state) {
            (TaskAction::Pause, "pause", "list.action.pause")
        } else if completed {
            (TaskAction::Open, "folder-open", "detail.openFile")
        } else if failed {
            (TaskAction::Start, "rotate-ccw", "list.action.retry")
        } else {
            (TaskAction::Start, "play", "list.action.start")
        };
        // A finished transfer needs no bar; its state already says so.
        let show_progress = !completed && (active(&task.state) || task.downloaded_bytes > 0);
        let summary = match (&task.error, completed) {
            (Some(error), _) if failed => error.clone(),
            (_, true) => bytes(task.total_bytes.or(Some(task.downloaded_bytes))),
            _ => bytes_pair(task.downloaded_bytes, task.total_bytes),
        };
        let reading = if !active(&task.state) {
            format!("{:.0}%", progress * 100.)
        } else if task.state == TaskState::Seeding {
            speed(rate.1)
        } else if rate.0 > 0 && task.total_bytes.is_some() && pane_width > px(LIST_ROW_ETA_WIDTH) {
            format!(
                "{} · {}",
                speed(rate.0),
                eta(task.downloaded_bytes, task.total_bytes, rate.0)
            )
        } else {
            speed(rate.0)
        };
        let information = v_flex()
            .flex_1()
            .min_w_0()
            .gap(px(5.))
            .child(
                h_flex()
                    .w_full()
                    .min_w_0()
                    .h(px(22.))
                    .gap_2()
                    .child(
                        icon_view(file_glyph)
                            .size(px(20.))
                            .flex_shrink_0()
                            .text_color(if selected {
                                cx.theme().primary
                            } else {
                                cx.theme().muted_foreground
                            }),
                    )
                    .child(
                        div()
                            .id(("task-name", id.as_u128() as usize))
                            .flex_1()
                            .min_w_0()
                            .max_w(name_width)
                            .text_size(px(14.))
                            .font_medium()
                            .whitespace_nowrap()
                            .overflow_hidden()
                            .child(visible_name)
                            .hover_tooltip("name-tooltip", name),
                    ),
            )
            .child(
                h_flex()
                    .h(px(16.))
                    .gap_2()
                    .text_xs()
                    .tabular()
                    .child(
                        h_flex()
                            .flex_shrink_0()
                            .gap_1()
                            .text_color(state_text(&task.state, cx))
                            .when_some(state_icon(&task.state), |label, icon| {
                                label.child(icon_view(icon).size(px(13.)))
                            })
                            .child(self.tr(&format!("state.{:?}", task.state))),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_color(cx.theme().muted_foreground)
                            .child(summary),
                    )
                    .when(show_progress, |row| {
                        row.child(
                            div()
                                .flex_shrink_0()
                                .text_color(cx.theme().muted_foreground)
                                .child(reading),
                        )
                    }),
            )
            .when(show_progress, |column| {
                column.child(progress_bar(progress, color, 4., cx))
            });
        div()
            .h(px(84.))
            .px_3()
            .py(px(2.))
            .child(
                h_flex()
                    .id(SharedString::from(id.to_string()))
                    .h_full()
                    .items_center()
                    .px_3()
                    .py(px(10.))
                    .gap_3()
                    .rounded(px(10.))
                    .border_1()
                    .border_color(if highlighted {
                        cx.theme().primary.opacity(0.18)
                    } else {
                        transparent_black()
                    })
                    .when(highlighted, |v| v.bg(cx.theme().list_active))
                    .when(!highlighted, |v| v.hover(|v| v.bg(cx.theme().list_hover)))
                    .cursor_pointer()
                    .on_click(cx.listener(move |this, event: &ClickEvent, window, cx| {
                        if this.selection_mode || event.modifiers().platform {
                            this.selection_mode = true;
                            if !this.checked.insert(id) {
                                this.checked.remove(&id);
                            }
                            window.focus(&this.focus);
                            cx.notify();
                        } else {
                            this.select(id, window, cx);
                        }
                    }))
                    .when(self.selection_mode, |row| {
                        row.child(
                            h_flex()
                                .w(px(24.))
                                .h(px(32.))
                                .flex_shrink_0()
                                .justify_center()
                                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                                .child(
                                    Checkbox::new(("check", id.as_u128() as usize))
                                        .w(px(24.))
                                        .h(px(32.))
                                        .items_center()
                                        .justify_center()
                                        .checked(checked)
                                        .on_click(cx.listener(move |this, checked, _, cx| {
                                            cx.stop_propagation();
                                            if *checked {
                                                this.checked.insert(id);
                                            } else {
                                                this.checked.remove(&id);
                                            }
                                            cx.notify();
                                        })),
                                ),
                        )
                    })
                    .child(information)
                    .child(
                        div()
                            .flex_shrink_0()
                            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                            .child(
                                Button::new(("primary", id.as_u128() as usize))
                                    .ghost()
                                    .size(px(32.))
                                    .rounded_full()
                                    .p_0()
                                    .when(selected, |button| {
                                        button
                                            .bg(cx.theme().background)
                                            .border_color(cx.theme().border)
                                    })
                                    .child(icon_view(icon).size(px(18.)))
                                    .hover_tooltip("task-action-tooltip", self.tr(action_label))
                                    .disabled(
                                        self.busy
                                            || self.filter == Filter::Trash
                                            || !(active(&task.state)
                                                || can_start(&task.state)
                                                || task.state == TaskState::Completed),
                                    )
                                    .on_click(cx.listener(move |this, _, window, cx| {
                                        this.act(vec![id], primary, window, cx)
                                    })),
                            ),
                    ),
            )
            .into_any_element()
    }
    pub(super) fn task_list(
        &self,
        detail_progress: f32,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let tasks = self.visible(cx);
        let count = tasks.len();
        let trash = self.filter == Filter::Trash;
        // Center the empty message in the whole pane rather than just the space
        // below its controls. Reserve enough room for wrapped copy in short windows.
        let controls_height = px(LIST_HEADER_HEIGHT + LIST_SEARCH_HEIGHT + LIST_BATCH_HEIGHT);
        let empty_bottom_inset = controls_height.min(
            (window.viewport_size().height - px(24.) - controls_height - px(160.)).max(px(0.)),
        );
        let ids = Rc::new(batch_targets(&tasks, self.selection_mode, &self.checked));
        let mut eligible = tasks
            .iter()
            .filter(|t| !self.selection_mode || self.checked.contains(&t.id));
        let start_enabled = eligible.clone().any(|t| can_start(&t.state));
        let pause_enabled = eligible.clone().any(|t| active(&t.state));
        let stop_enabled = eligible.any(|t| can_stop(&t.state));
        let pause = ids.clone();
        let start = ids.clone();
        let delete = ids.clone();
        let stop = ids.clone();
        let sort_options = [
            (0, self.tr("list.sort.added")),
            (1, self.tr("list.sort.name")),
            (2, self.tr("list.sort.speed")),
        ];
        let selected_sort = self.sort;
        let sort_view = cx.entity().downgrade();
        let searching = self.search.focus_handle(cx).is_focused(window);
        let available = content_width(window);
        let wide = wide_layout(window);
        let pane_width = if wide {
            available - (available - list_width(window)) * detail_progress
        } else {
            available
        };
        let mut pane = pane(cx).map(|pane| {
            if wide {
                pane.w(pane_width).flex_shrink_0()
            } else {
                pane.flex_1()
            }
        });
        pane = pane
            .child(
                h_flex()
                    .h(px(LIST_HEADER_HEIGHT))
                    .px(px(LIST_CONTENT_INSET))
                    .gap_2()
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_size(px(19.))
                            .font_semibold()
                            .child(self.tr(filter_label(self.filter))),
                    )
                    .child(
                        self.action_button("new-download", "plus", "native.newTask")
                            .primary()
                            .when(pane_width > px(560.), |button| {
                                button.child(key_hint("⌘N", cx.theme().primary_foreground))
                            })
                            .hover_tooltip(
                                "new-download-tooltip",
                                format!("{} · ⌘N", self.tr("list.newDownload")),
                            )
                            .disabled(self.loading)
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.open_form(FormKind::Create, window, cx)
                            })),
                    )
                    .when(self.selected.is_some(), |header| {
                        header.child(
                            self.icon_button("detail", "panel-right", "list.toggleDetail")
                                .size(px(32.))
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.preferences.detail_open = !this.preferences.detail_open;
                                    this.persist(cx);
                                })),
                        )
                    }),
            )
            .child(
                h_flex().px(px(LIST_CONTENT_INSET)).child(
                    h_flex()
                        .w_full()
                        .min_w_0()
                        .h(px(LIST_SEARCH_HEIGHT))
                        .rounded(px(9.))
                        .border_1()
                        .border_color(if searching {
                            cx.theme().ring
                        } else {
                            cx.theme().border.opacity(0.8)
                        })
                        .bg(cx.theme().muted)
                        .child(
                            div().flex_1().min_w_0().child(
                                Input::new(&self.search)
                                    .prefix(
                                        icon_view("search")
                                            .size(px(15.))
                                            .text_color(cx.theme().muted_foreground),
                                    )
                                    .h(px(30.))
                                    .text_size(px(13.))
                                    .appearance(false)
                                    .cleanable(true),
                            ),
                        )
                        .child(
                            div()
                                .w(px(1.))
                                .h(px(16.))
                                .flex_shrink_0()
                                .bg(cx.theme().border),
                        )
                        .child(
                            control("sort")
                                .ghost()
                                .h(px(28.))
                                .px_2()
                                .mx(px(2.))
                                .flex_shrink_0()
                                .child(
                                    h_flex()
                                        .gap_1p5()
                                        .text_size(px(12.))
                                        .text_color(cx.theme().muted_foreground)
                                        .child(sort_options[selected_sort as usize].1.clone())
                                        .child(icon_view("chevrons-up-down").size(px(13.))),
                                )
                                .dropdown_menu_with_anchor(
                                    Corner::TopRight,
                                    move |mut menu, _, _| {
                                        for (value, label) in &sort_options {
                                            let value = *value;
                                            let view = sort_view.clone();
                                            menu = menu.item(
                                                PopupMenuItem::new(label.clone())
                                                    .checked(value == selected_sort)
                                                    .on_click(move |_, _, cx| {
                                                        let _ = view.update(cx, |this, cx| {
                                                            this.sort = value;
                                                            this.list_scroll.scroll_to_item(
                                                                0,
                                                                ScrollStrategy::Top,
                                                            );
                                                            cx.notify();
                                                        });
                                                    }),
                                            );
                                        }
                                        menu
                                    },
                                )
                                .hover_tooltip("sort-tooltip", self.tr("list.sortTasks")),
                        ),
                ),
            );
        pane = pane
            .child(
                h_flex()
                    .h(px(LIST_BATCH_HEIGHT))
                    .px(px(LIST_CONTENT_INSET))
                    .gap_2()
                    .child(
                        h_flex()
                            .flex_1()
                            .min_w_0()
                            .gap_2()
                            .child(
                                div()
                                    .min_w_0()
                                    .truncate()
                                    .text_xs()
                                    .tabular()
                                    .text_color(if self.selection_mode {
                                        cx.theme().link
                                    } else {
                                        cx.theme().muted_foreground
                                    })
                                    .child(if self.selection_mode {
                                        self.tr("list.selected")
                                            .replace("{count}", &ids.len().to_string())
                                    } else {
                                        self.tr(if count == 1 {
                                            "native.taskCount.one"
                                        } else {
                                            "native.taskCount"
                                        })
                                        .replace("{count}", &count.to_string())
                                    }),
                            )
                            .child(
                                control("selection-mode")
                                    .when(!self.selection_mode, |button| button.ghost())
                                    .h(px(28.))
                                    .px(px(10.))
                                    .flex_shrink_0()
                                    .child(
                                        div()
                                            .text_size(px(12.))
                                            .font_weight(FontWeight::NORMAL)
                                            .child(self.tr(if self.selection_mode {
                                                "native.finishSelection"
                                            } else {
                                                "native.multiSelect"
                                            })),
                                    )
                                    .disabled(tasks.is_empty() && !self.selection_mode)
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.selection_mode = !this.selection_mode;
                                        this.checked.clear();
                                        window.focus(&this.focus);
                                        cx.notify();
                                    })),
                            ),
                    )
                    .child(
                        h_flex()
                            .flex_shrink_0()
                            .gap(px(2.))
                            .when(!trash, |actions| {
                                actions
                                    .child(
                                        self.icon_button(
                                            "start-batch",
                                            "play",
                                            "native.startSelected",
                                        )
                                        .size(px(32.))
                                        .disabled(self.busy || !start_enabled)
                                        .on_click(
                                            cx.listener(move |this, _, window, cx| {
                                                this.act(
                                                    start.to_vec(),
                                                    TaskAction::Start,
                                                    window,
                                                    cx,
                                                )
                                            }),
                                        ),
                                    )
                                    .child(
                                        self.icon_button(
                                            "pause-batch",
                                            "pause",
                                            "list.pauseSelected",
                                        )
                                        .size(px(32.))
                                        .disabled(self.busy || !pause_enabled)
                                        .on_click(
                                            cx.listener(move |this, _, window, cx| {
                                                this.act(
                                                    pause.to_vec(),
                                                    TaskAction::Pause,
                                                    window,
                                                    cx,
                                                )
                                            }),
                                        ),
                                    )
                                    .child(
                                        self.icon_button(
                                            "stop-batch",
                                            "square",
                                            "list.action.stop",
                                        )
                                        .size(px(32.))
                                        .disabled(self.busy || !stop_enabled)
                                        .on_click(
                                            cx.listener(move |this, _, window, cx| {
                                                this.act(
                                                    stop.to_vec(),
                                                    TaskAction::Stop,
                                                    window,
                                                    cx,
                                                )
                                            }),
                                        ),
                                    )
                            })
                            .when(!trash && self.selection_mode, |actions| {
                                actions.child(
                                    div().w(px(1.)).h(px(16.)).mx(px(4.)).bg(cx.theme().border),
                                )
                            })
                            // Removal always needs a deliberate selection. Only
                            // Trash offers clearing everything that is listed.
                            .when(trash || self.selection_mode, |actions| {
                                actions.child(
                                    self.icon_button(
                                        "delete-batch",
                                        "trash-2",
                                        if trash {
                                            "list.clearTrash"
                                        } else {
                                            "confirm.moveTrash"
                                        },
                                    )
                                    .size(px(32.))
                                    .when(!ids.is_empty(), |button| {
                                        button.text_color(cx.theme().danger)
                                    })
                                    .disabled(self.busy || ids.is_empty())
                                    .on_click(cx.listener(
                                        move |this, _, window, cx| {
                                            this.act(
                                                delete.to_vec(),
                                                if trash {
                                                    TaskAction::Delete(false)
                                                } else {
                                                    TaskAction::Trash
                                                },
                                                window,
                                                cx,
                                            )
                                        },
                                    )),
                                )
                            }),
                    ),
            )
            .child(if self.loading {
                empty(
                    "loader-circle",
                    self.tr("native.loading"),
                    self.tr("native.loadingCopy"),
                    cx,
                )
                .pb(empty_bottom_inset)
                .into_any_element()
            } else if tasks.is_empty() {
                let library_empty = !self
                    .store
                    .tasks
                    .iter()
                    .any(|t| Filter::All.matches(t, &self.preferences.trash));
                let narrowed = !trash && !library_empty;
                empty(
                    if trash {
                        "trash-2"
                    } else if narrowed {
                        "search"
                    } else {
                        "download"
                    },
                    self.tr(if trash {
                        "list.empty.trash.title"
                    } else if narrowed {
                        "list.empty.matches.title"
                    } else {
                        "list.empty.downloads.title"
                    }),
                    self.tr(if trash {
                        "list.empty.trash.copy"
                    } else if narrowed {
                        "list.empty.matches.copy"
                    } else {
                        "list.empty.downloads.copy"
                    }),
                    cx,
                )
                .when(!trash && library_empty, |view| {
                    view.child(
                        self.action_button("empty-new-download", "plus", "list.newDownload")
                            .mt_3()
                            .primary()
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.open_form(FormKind::Create, window, cx)
                            })),
                    )
                })
                .when(narrowed, |view| {
                    view.child(
                        control("show-all-downloads")
                            .mt_3()
                            .label(self.tr("native.showAll"))
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.search
                                    .update(cx, |input, cx| input.set_value("", window, cx));
                                this.select_filter(Filter::All, cx);
                            })),
                    )
                })
                .pb(empty_bottom_inset)
                .into_any_element()
            } else {
                let view = cx.entity();
                scroll_mask(
                    uniform_list("tasks", tasks.len(), move |range, _, cx| {
                        view.update(cx, |this, cx| {
                            range
                                .map(|index| this.row(&tasks[index], pane_width, cx))
                                .collect::<Vec<_>>()
                        })
                    })
                    .size_full()
                    .track_scroll(self.list_scroll.clone()),
                    &self.list_scroll.0.borrow().base_handle,
                    cx.theme().background,
                )
                .flex_1()
                .into_any_element()
            });
        pane.into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::{batch_targets, ellipsize_task_name};
    use fluxion_core::TaskState;
    use std::collections::BTreeSet;

    #[gpui::test]
    fn task_name_ellipsis_recomputes_for_narrower_and_wider_columns(cx: &mut gpui::TestAppContext) {
        cx.update(|cx| {
            let name =
                "中文文件名-very-long-filename-with-size-and-protocol-aligned-on-one-line.bin";
            let wide = ellipsize_task_name(name, gpui::px(240.), cx);
            let narrow = ellipsize_task_name(name, gpui::px(100.), cx);
            for visible in [&wide, &narrow] {
                assert!(visible.ends_with('…'));
                assert!(name.starts_with(visible.trim_end_matches('…')));
            }
            assert!(narrow.chars().count() < wide.chars().count());
            assert_eq!(
                ellipsize_task_name(name, gpui::px(4096.), cx).as_ref(),
                name
            );
            assert_eq!(
                ellipsize_task_name("中文.zip", gpui::px(240.), cx).as_ref(),
                "中文.zip"
            );
        });
    }

    #[test]
    fn clearing_last_selection_never_targets_all_tasks() {
        let tasks = vec![
            std::rc::Rc::new(crate::tests::task(TaskState::Queued)),
            std::rc::Rc::new(crate::tests::task(TaskState::Paused)),
        ];
        let mut checked = BTreeSet::new();
        assert_eq!(batch_targets(&tasks, false, &checked).len(), 2);
        assert!(batch_targets(&tasks, true, &checked).is_empty());
        checked.insert(tasks[0].id);
        assert_eq!(batch_targets(&tasks, true, &checked), vec![tasks[0].id]);
        checked.clear();
        assert!(batch_targets(&tasks, true, &checked).is_empty());
        // A checked task outside the current search/filter is not a batch target.
        checked.insert(uuid::Uuid::new_v4());
        assert!(batch_targets(&tasks, true, &checked).is_empty());
    }
}
