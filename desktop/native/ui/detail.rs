use super::*;
use crate::speed::{SpeedChart, sample_age};
use crate::ui_style::{
    card, collapse_card, control, error_banner, group_title, progress_bar, scroll_mask, separator,
};

const DETAIL_SECTION_GAP: f32 = 20.;
const DETAIL_FIELD_GAP: f32 = 12.;
const DETAIL_CHART_HEIGHT: f32 = 96.;
const BT_FILE_HEIGHT: f32 = 52.;
const FACT_LABEL_WIDTH: f32 = 104.;
/// Pane and card borders and insets, the label, the gaps and one icon button.
const FACT_CHROME: f32 = 48. + 4. + 24. + FACT_LABEL_WIDTH + 24. + 28.;

fn fact(label: String, value: impl IntoElement, action: Option<AnyElement>, cx: &App) -> Div {
    h_flex()
        .w_full()
        .min_w_0()
        .min_h(px(40.))
        .px_3()
        .gap_3()
        .child(
            div()
                .w(px(FACT_LABEL_WIDTH))
                .flex_shrink_0()
                .child(hint(label, cx)),
        )
        .child(
            div()
                .flex_1()
                .min_w_0()
                .text_size(px(13.))
                .whitespace_nowrap()
                .overflow_hidden()
                .child(value),
        )
        .children(action)
}
fn fact_group(rows: Vec<Div>, cx: &App) -> Div {
    let last = rows.len().saturating_sub(1);
    card(cx).children(rows.into_iter().enumerate().map(|(index, row)| {
        v_flex()
            .child(row)
            .when(index < last, |view| view.child(separator(cx)))
    }))
}

impl Workspace {
    pub(super) fn detail_pane(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let surface = cx.theme().background;
        let pane_width = inspector_width(window);
        let Some(detail) = &self.detail else {
            return pane(cx)
                .flex_1()
                // A selected task is about to arrive; do not flash the empty copy.
                .when(self.selected.is_none(), |view| {
                    view.child(empty(
                        "info",
                        self.tr("task.empty.title"),
                        self.tr("task.empty.copy"),
                        cx,
                    ))
                })
                .into_any_element();
        };
        let task = &detail.task;
        let id = task.id;
        let color = state_color(&task.state, cx);
        let rate = self.store.speeds.get(&id).copied().unwrap_or_default();
        let progress = percent(task.downloaded_bytes, task.total_bytes);
        let trash = self.preferences.trash.contains(&id);
        let source = match &task.kind {
            TaskKind::Http(c) => c.url.to_string(),
            TaskKind::Ftp(c) => c.url.to_string(),
            TaskKind::Sftp(c) => c.url.to_string(),
            TaskKind::Bt(c) => match &c.source {
                BtSource::Magnet(s) => s.clone(),
                BtSource::TorrentFile(p) => p.to_string_lossy().into_owned(),
            },
        };
        // A task that failed early still has a recognizable name in its link.
        let linked_name = (task.state == TaskState::Failed)
            .then(|| url::Url::parse(&source).ok())
            .flatten()
            .and_then(|url| url.path_segments()?.next_back().map(str::to_owned))
            .filter(|name| !name.is_empty());
        let name = self.task_name(
            task.file_name.as_deref().or(linked_name.as_deref()),
            &task.state,
        );
        let protocol = match task.kind.download_kind() {
            DownloadKind::Http => "HTTP",
            DownloadKind::Ftp => "FTP",
            DownloadKind::Sftp => "SFTP",
            DownloadKind::Bt => "BT",
        };
        let size = task
            .total_bytes
            .map(|size| bytes(Some(size)))
            .unwrap_or_default();
        let text_width = |text: &str, font_size, weight| {
            let mut run = window.text_style().to_run(text.len());
            run.font = font(".SystemUIFont");
            run.font.weight = weight;
            window
                .text_system()
                .shape_line(text.to_owned().into(), font_size, &[run], None)
                .width
                .ceil()
        };
        let size_width = text_width(&size, px(13.), FontWeight::NORMAL);
        let tag_width = text_width(protocol, px(11.), FontWeight::MEDIUM) + px(16.);
        // Reserve the body insets, icon, gaps, size and tag before truncating
        // the name, so metadata stays on the same line even in a narrow pane.
        let name_width =
            (pane_width - px(50. + 28. + 24. + 8.) - size_width - tag_width).max(px(0.));
        let mut name_font = font(".SystemUIFont");
        name_font.weight = FontWeight::SEMIBOLD;
        let visible_name = cx
            .text_system()
            .line_wrapper(name_font, px(18.))
            .truncate_line(name.clone().into(), name_width, "…", &mut Vec::new());
        let mut body = v_flex()
            .w_full()
            .flex_shrink_0()
            .gap(px(DETAIL_SECTION_GAP))
            .child(
                h_flex()
                    .w_full()
                    .min_w_0()
                    .gap_3()
                    .child(
                        div().size(px(28.)).flex_shrink_0().child(
                            icon_view(file_icon(&name))
                                .size(px(28.))
                                .text_color(cx.theme().primary),
                        ),
                    )
                    .child(
                        h_flex()
                            .min_w_0()
                            .flex_1()
                            .gap_2()
                            .child(
                                div()
                                    .max_w(name_width)
                                    .min_w_0()
                                    .text_size(px(18.))
                                    .font_semibold()
                                    .whitespace_nowrap()
                                    .overflow_hidden()
                                    .line_height(relative(1.25))
                                    .child(visible_name),
                            )
                            .child(
                                div()
                                    .flex_shrink_0()
                                    .text_size(px(13.))
                                    .whitespace_nowrap()
                                    .text_color(cx.theme().muted_foreground)
                                    .child(size),
                            ),
                    )
                    .child(
                        h_flex()
                            .w(tag_width)
                            .h(px(22.))
                            .flex_shrink_0()
                            .justify_center()
                            .rounded(px(6.))
                            .bg(cx.theme().secondary)
                            .text_size(px(11.))
                            .font_medium()
                            .text_color(cx.theme().muted_foreground)
                            .child(protocol),
                    ),
            )
            // Nothing was transferred, so the failure below is the whole story.
            .when(
                task.state != TaskState::Failed || task.downloaded_bytes > 0,
                |view| {
                    view.child(
                        card(cx)
                            .p_4()
                            .gap_3()
                            .child(
                                h_flex()
                                    .items_end()
                                    .justify_between()
                                    .tabular()
                                    .child(
                                        div()
                                            .text_size(px(30.))
                                            .line_height(px(34.))
                                            .font_semibold()
                                            // Without a known size there is no percentage.
                                            .child(if task.total_bytes.is_some() {
                                                format!("{:.1}%", progress * 100.)
                                            } else {
                                                bytes(Some(task.downloaded_bytes))
                                            }),
                                    )
                                    .child(
                                        div()
                                            .pb_1()
                                            .text_size(px(13.))
                                            .text_color(cx.theme().muted_foreground)
                                            .child(bytes_pair(
                                                task.downloaded_bytes,
                                                task.total_bytes,
                                            )),
                                    ),
                            )
                            .child(progress_bar(progress, color, 8., cx))
                            .when(active(&task.state), |view| {
                                view.child(separator(cx).mt_1()).child(
                                    h_flex()
                                        .gap_4()
                                        .child(metric(
                                            self.tr("detail.downSpeed"),
                                            speed(rate.0),
                                            cx,
                                        ))
                                        .child(metric(self.tr("detail.upSpeed"), speed(rate.1), cx))
                                        .child(metric(
                                            self.tr("detail.remaining"),
                                            eta(task.downloaded_bytes, task.total_bytes, rate.0),
                                            cx,
                                        )),
                                )
                            }),
                    )
                },
            );
        let mut actions = h_flex().flex_shrink_0().gap_2();
        if trash {
            actions = actions.child(
                self.action_button("restore", "undo-2", "native.restore")
                    .primary()
                    .disabled(self.busy)
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.act(vec![id], TaskAction::Restore, window, cx)
                    })),
            );
        } else {
            if can_start(&task.state) {
                actions = actions.child(
                    if task.state == TaskState::Failed {
                        self.action_button("start", "rotate-ccw", "list.action.retry")
                    } else {
                        self.action_button("start", "play", "list.action.start")
                    }
                    .primary()
                    .disabled(self.busy)
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.act(vec![id], TaskAction::Start, window, cx)
                    })),
                );
            }
            if active(&task.state) {
                actions = actions.child(
                    self.action_button("pause", "pause", "list.action.pause")
                        .primary()
                        .disabled(self.busy)
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.act(vec![id], TaskAction::Pause, window, cx)
                        })),
                );
            }
            if task.state == TaskState::Completed {
                actions = actions
                    .child(
                        self.action_button("open", "external-link", "detail.openFile")
                            .primary()
                            .disabled(self.busy)
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.act(vec![id], TaskAction::Open, window, cx)
                            })),
                    )
                    .child(
                        self.icon_button("reveal", "folder-open", "detail.revealFinder")
                            .disabled(self.busy)
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.act(vec![id], TaskAction::Reveal, window, cx)
                            })),
                    );
            }
            if can_stop(&task.state) {
                actions = actions.child(
                    self.action_button("stop", "square", "list.action.stop")
                        .ghost()
                        .disabled(self.busy)
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.act(vec![id], TaskAction::Stop, window, cx)
                        })),
                );
            }
        }
        actions = actions.child(
            self.icon_button(
                "trash",
                "trash-2",
                if trash {
                    "list.action.deletePermanent"
                } else {
                    "confirm.moveTrash"
                },
            )
            .text_color(cx.theme().muted_foreground)
            .disabled(self.busy)
            .on_click(cx.listener(move |this, _, window, cx| {
                this.act(
                    vec![id],
                    if trash {
                        TaskAction::Delete(false)
                    } else {
                        TaskAction::Trash
                    },
                    window,
                    cx,
                )
            })),
        );
        body = v_flex()
            .w_full()
            .flex_shrink_0()
            .px(px(24.))
            .pt(px(12.))
            .pb(px(24.))
            .gap(px(DETAIL_SECTION_GAP))
            .child(body);
        if let Some(error) = &task.error {
            body = body.child(error_banner(
                Some(self.tr("detail.failed")),
                error.clone(),
                Some(self.tr("detail.failedHint")),
                cx,
            ));
        }
        if active(&task.state) && task.state != TaskState::Seeding {
            body = body.child(self.speed_card(id, cx));
        }
        // GPUI's flex text measurement can cache an unconstrained width. Shape
        // visible values against the pane while copying retains the full text.
        let value_width = (pane_width - px(FACT_CHROME)).max(px(0.));
        let shorten = |value: String| {
            cx.text_system()
                .line_wrapper(font(".SystemUIFont"), px(13.))
                .truncate_line(value.into(), value_width, "…", &mut Vec::new())
        };
        let fact_button = |id: &'static str, icon: &str| {
            control(id)
                .ghost()
                .size(px(28.))
                .p_0()
                .flex_shrink_0()
                .text_color(cx.theme().muted_foreground)
                .child(icon_view(icon).size(px(16.)))
        };
        let mut facts = vec![
            fact(
                self.tr("new.saveTo"),
                shorten(task.save_dir.to_string_lossy().into_owned()),
                Some(
                    fact_button("open-save-directory", "folder-open")
                        .hover_tooltip("folder-tooltip", self.tr("native.openFolder"))
                        .disabled(self.busy)
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.act(vec![id], TaskAction::OpenFolder, window, cx)
                        }))
                        .into_any_element(),
                ),
                cx,
            ),
            fact(
                self.tr("detail.source"),
                shorten(source.clone()),
                Some(
                    fact_button("copy-source", "copy")
                        .hover_tooltip("copy-tooltip", self.tr("native.copySource"))
                        .on_click(move |_, _, cx| {
                            cx.write_to_clipboard(ClipboardItem::new_string(source.clone()))
                        })
                        .into_any_element(),
                ),
                cx,
            ),
            fact(
                self.tr("detail.created"),
                task.created_at
                    .with_timezone(&chrono::Local)
                    .format(&self.tr("detail.dateTimeFormat"))
                    .to_string(),
                None,
                cx,
            ),
        ];
        match &task.kind {
            TaskKind::Http(config) => facts.push(fact(
                self.tr("new.maxConnections"),
                config.max_connections.unwrap_or(16).to_string(),
                None,
                cx,
            )),
            TaskKind::Bt(config) => {
                if let Some(bt) = &self.bt {
                    facts.push(fact(
                        self.tr("fields.shareRatio"),
                        format!("{:.2}", bt.seed_ratio.unwrap_or(0.)),
                        None,
                        cx,
                    ));
                }
                facts.push(fact(
                    self.tr("fields.seedAfter"),
                    self.tr(if config.enable_seeding {
                        "native.on"
                    } else {
                        "native.off"
                    }),
                    None,
                    cx,
                ));
            }
            _ => (),
        }
        if let Some(username) = &detail.credentials.username {
            facts.push(fact(
                self.tr("credentials.username"),
                shorten(username.clone()),
                None,
                cx,
            ));
        }
        body = body.child(
            v_flex()
                .gap(px(DETAIL_FIELD_GAP))
                .child(group_title(self.tr("native.fileDetails")))
                .child(fact_group(facts, cx)),
        );
        let limits = v_flex().gap(px(DETAIL_FIELD_GAP)).child(
            h_flex()
                .gap_4()
                .child(metric(
                    self.tr("detail.downloadLimit"),
                    task.limits
                        .download_bytes_per_second
                        .map(speed)
                        .unwrap_or_else(|| self.tr("common.unlimited")),
                    cx,
                ))
                .child(metric(
                    self.tr("detail.uploadLimit"),
                    task.limits
                        .upload_bytes_per_second
                        .map(speed)
                        .unwrap_or_else(|| self.tr("common.unlimited")),
                    cx,
                )),
        );
        let header = control("detail-limits-toggle")
            .ghost()
            .on_click(cx.listener(|this, _, _, cx| {
                this.detail_limits.toggle();
                cx.notify();
            }));
        let edit = self
            .action_button("edit-limits", "pencil", "native.edit")
            .ghost()
            .h(px(28.))
            .disabled(self.busy)
            .on_click(cx.listener(move |this, _, window, cx| {
                this.open_form(FormKind::Limits(id), window, cx)
            }));
        let limits_title = self.tr("detail.rateLimits");
        body = body.child(collapse_card(
            &mut self.detail_limits,
            header,
            limits_title,
            Some(edit),
            limits,
            window,
            cx,
        ));
        if let TaskKind::Http(config) = &task.kind
            && (!config.headers.is_empty() || !detail.credentials.headers.is_empty())
        {
            let headers = config
                .headers
                .iter()
                .chain(detail.credentials.headers.iter())
                .map(|header| fact(header.name.clone(), shorten(header.value.clone()), None, cx))
                .collect();
            body = body.child(
                v_flex()
                    .gap(px(DETAIL_FIELD_GAP))
                    .child(group_title(self.tr("credentials.requestHeaders")))
                    .child(fact_group(headers, cx)),
            );
        }
        if matches!(task.kind, TaskKind::Bt(_)) {
            if let Some(bt) = &self.bt {
                let have = (0..bt.total_pieces)
                    .filter(|i| {
                        bt.piece_haves
                            .get((*i / 8) as usize)
                            .is_some_and(|byte| byte & (1 << (7 - i % 8)) != 0)
                    })
                    .count();
                let mut pieces = h_flex().flex_wrap().gap(px(3.));
                // Each cell aggregates an even range, so very large torrents remain cheap to render.
                let group = bt.total_pieces.max(1).div_ceil(240);
                for start in (0..bt.total_pieces).step_by(group as usize) {
                    let end = start.saturating_add(group).min(bt.total_pieces);
                    let complete = (start..end).all(|i| {
                        bt.piece_haves
                            .get((i / 8) as usize)
                            .is_some_and(|byte| byte & (1 << (7 - i % 8)) != 0)
                    });
                    pieces = pieces.child(div().size(px(8.)).rounded(px(2.)).bg(if complete {
                        cx.theme().success
                    } else {
                        cx.theme().foreground.opacity(0.10)
                    }));
                }
                let view = cx.entity();
                let file_count = bt.files.len();
                let files = uniform_list(
                    SharedString::from(format!("bt-files-{id}")),
                    file_count,
                    move |range, _, cx| {
                        let workspace = view.read(cx);
                        let Some(snapshot) = &workspace.bt else {
                            return Vec::new();
                        };
                        range
                            .filter_map(|index| snapshot.files.get(index))
                            .map(|file| {
                                v_flex()
                                    .h(px(BT_FILE_HEIGHT))
                                    .px_3()
                                    .justify_center()
                                    .gap(px(6.))
                                    .child(
                                        h_flex()
                                            .gap_3()
                                            .child(
                                                div()
                                                    .flex_1()
                                                    .min_w_0()
                                                    .truncate()
                                                    .text_size(px(13.))
                                                    .child(file.name.clone()),
                                            )
                                            .child(
                                                hint(
                                                    bytes_pair(file.downloaded, Some(file.size)),
                                                    cx,
                                                )
                                                .flex_shrink_0()
                                                .tabular(),
                                            ),
                                    )
                                    .child(progress_bar(
                                        percent(file.downloaded, Some(file.size)),
                                        if file.downloaded >= file.size {
                                            cx.theme().success
                                        } else {
                                            cx.theme().primary
                                        },
                                        4.,
                                        cx,
                                    ))
                            })
                            .collect::<Vec<_>>()
                    },
                )
                .w_full()
                .h(px(BT_FILE_HEIGHT * file_count.min(6) as f32))
                .flex_shrink_0();
                body = body.child(
                    v_flex()
                        .gap(px(DETAIL_FIELD_GAP))
                        .child(group_title(format!(
                            "{} · {have}/{}",
                            self.tr("bt.pieces"),
                            bt.total_pieces
                        )))
                        .child(card(cx).p_3().child(pieces)),
                );
                if file_count > 0 {
                    body = body.child(
                        v_flex()
                            .gap(px(DETAIL_FIELD_GAP))
                            .child(group_title(
                                self.tr("bt.files")
                                    .replace("{count}", &file_count.to_string()),
                            ))
                            .child(card(cx).py_1().overflow_hidden().child(files)),
                    );
                }
            } else {
                body = body.child(hint(self.tr("bt.unavailable"), cx));
            }
        }
        pane(cx)
            .flex_1()
            .child(
                h_flex()
                    .h(px(60.))
                    .flex_shrink_0()
                    .pl_6()
                    // The 20 px glyph sits inside a 36 px hit target. Offset
                    // its 8 px inset so it aligns with the body's right edge.
                    .pr_4()
                    .gap_2()
                    .child(
                        h_flex().flex_1().min_w_0().child(
                            h_flex()
                                .h(px(26.))
                                .px(px(10.))
                                .gap_1p5()
                                .rounded_full()
                                .bg(color.opacity(0.10))
                                .text_xs()
                                .font_medium()
                                .text_color(state_text(&task.state, cx))
                                .child(match state_icon(&task.state) {
                                    Some(icon) => icon_view(icon).size(px(14.)).into_any_element(),
                                    None => div()
                                        .size(px(6.))
                                        .rounded_full()
                                        .bg(color)
                                        .into_any_element(),
                                })
                                .child(self.tr(&format!("state.{:?}", task.state))),
                        ),
                    )
                    .child(actions)
                    .child(
                        div()
                            .w(px(1.))
                            .h(px(16.))
                            .flex_shrink_0()
                            .bg(cx.theme().border.opacity(0.7)),
                    )
                    .child(
                        self.icon_button("close-detail", "panel-right-close", "common.close")
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.preferences.detail_open = false;
                                this.persist(cx);
                            })),
                    ),
            )
            .child(
                scroll_mask(
                    div()
                        .id("detail-scroll")
                        .size_full()
                        .overflow_y_scroll()
                        .track_scroll(&self.detail_scroll)
                        .child(body),
                    &self.detail_scroll,
                    surface,
                )
                .flex_1(),
            )
            .into_any_element()
    }

    /// Download speed over the last minute, with each second readable on hover.
    fn speed_card(&self, id: TaskId, cx: &mut Context<Self>) -> Div {
        let history = self.store.history.get(&id);
        let samples = history.map(|h| h.samples()).unwrap_or_default();
        let peak = history.map(|h| h.peak()).unwrap_or_default();
        let count = samples.len();
        let marked = self.speed_marked.filter(|age| *age < count);
        let reading = match marked {
            Some(age) => format!(
                "{} · {}",
                speed(samples[count - 1 - age]),
                self.tr("native.secondsAgo")
                    .replace("{count}", &age.to_string())
            ),
            None => self.tr("native.peakSpeed").replace("{speed}", &speed(peak)),
        };
        let bounds = self.speed_bounds.clone();
        let measured = self.speed_bounds.clone();
        v_flex()
            .gap(px(DETAIL_FIELD_GAP))
            .child(
                h_flex()
                    .gap_2()
                    .child(group_title(self.tr("native.transferSpeed")))
                    .child(div().flex_1().child(hint(self.tr("native.lastMinute"), cx)))
                    .child(hint(reading, cx).tabular()),
            )
            .child(
                card(cx).p_3().child(
                    div()
                        .id("speed-chart")
                        .relative()
                        .w_full()
                        .h(px(DETAIL_CHART_HEIGHT))
                        .child(
                            SpeedChart {
                                samples,
                                color: cx.theme().primary,
                                surface: cx.theme().background,
                                guide: cx.theme().border,
                                marked,
                                live: true,
                            }
                            .render(),
                        )
                        .child(
                            canvas(move |area, _, _| measured.set(area), |_, _, _, _| ())
                                .absolute()
                                .inset_0()
                                .size_full(),
                        )
                        .on_mouse_move(cx.listener(move |this, event: &MouseMoveEvent, _, cx| {
                            let marked = sample_age(event.position.x, bounds.get(), count);
                            if this.speed_marked != marked {
                                this.speed_marked = marked;
                                cx.notify();
                            }
                        }))
                        .on_hover(cx.listener(|this, hovered: &bool, _, cx| {
                            if !hovered && this.speed_marked.take().is_some() {
                                cx.notify();
                            }
                        })),
                ),
            )
    }
}
