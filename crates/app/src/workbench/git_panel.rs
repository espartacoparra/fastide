//! Source Control panel: branch header, commit box, staged/unstaged lists with
//! hover actions, plus the center diff editor, and empty states.

use git::{side_by_side_diff, DiffKind, GitEntry, GitRepo};
use gpui::{
    div, px, rgb, Context, CursorStyle, Div, InteractiveElement, IntoElement, MouseButton,
    ParentElement, StatefulInteractiveElement, Styled,
};

use super::{InputFocus, Workbench, TABS_BAR_HEIGHT};
use crate::icons;
use crate::theme::hsla;

/// Diff currently shown in the center editor area.
pub(super) struct GitDiffView {
    pub entry: GitEntry,
    pub staged: bool,
    pub text: String,
}

fn status_color(code: char) -> u32 {
    match code {
        'M' => 0xe2c08d,
        'A' => 0x81b88b,
        'U' => 0x73c991,
        'D' => 0xc74e39,
        'R' | 'C' if code == 'R' => 0x73c991,
        _ => 0xe4676b,
    }
}

fn status_label(code: char) -> &'static str {
    match code {
        'M' => "Modified",
        'A' => "Added",
        'U' => "Untracked",
        'D' => "Deleted",
        'R' => "Renamed",
        _ => "Conflict",
    }
}

impl Workbench {
    // ───────────────────────────── actions ─────────────────────────────

    pub(super) fn commit_git(&mut self, cx: &mut Context<Self>) {
        let Some(repo) = &self.git_repo else {
            return;
        };
        match repo.commit(&self.git_commit_msg, true) {
            Ok(summary) => {
                self.git_commit_msg.clear();
                self.git_diff = None;
                self.git_feedback = Some((summary, false));
            }
            Err(err) => self.git_feedback = Some((err, true)),
        }
        self.git_confirm_discard = None;
        self.refresh_git(cx);
        cx.notify();
    }

    fn git_run(
        &mut self,
        cx: &mut Context<Self>,
        action: impl FnOnce(&GitRepo) -> Result<(), String>,
    ) {
        if let Some(repo) = &self.git_repo {
            self.git_feedback = action(repo).err().map(|e| (e, true));
        }
        self.git_confirm_discard = None;
        self.refresh_git(cx);
        self.reload_git_diff();
        cx.notify();
    }

    pub(super) fn git_stage_all(&mut self, cx: &mut Context<Self>) {
        self.git_run(cx, GitRepo::stage_all);
    }

    pub(super) fn git_unstage_all(&mut self, cx: &mut Context<Self>) {
        self.git_run(cx, GitRepo::unstage_all);
    }

    fn git_stage_entry(&mut self, entry: &GitEntry, cx: &mut Context<Self>) {
        let path = entry.path.clone();
        self.git_run(cx, |repo| repo.stage(&path));
    }

    fn git_unstage_entry(&mut self, entry: &GitEntry, cx: &mut Context<Self>) {
        let path = entry.path.clone();
        self.git_run(cx, |repo| repo.unstage(&path));
    }

    /// Two-step discard: first click arms it, second click deletes the changes.
    fn git_discard_entry(&mut self, entry: &GitEntry, cx: &mut Context<Self>) {
        if self.git_confirm_discard.as_deref() == Some(entry.path.as_str()) {
            let entry = entry.clone();
            self.git_run(cx, |repo| repo.discard(&entry));
            self.git_feedback = Some(("Changes discarded".to_string(), false));
        } else {
            self.git_confirm_discard = Some(entry.path.clone());
            cx.notify();
        }
    }

    pub(super) fn git_init(&mut self, cx: &mut Context<Self>) {
        let Some(dir) = self.workspace_dir().map(std::path::Path::to_path_buf) else {
            return;
        };
        match GitRepo::init(&dir) {
            Ok(repo) => {
                self.git_repo = Some(repo);
                self.git_feedback = Some(("Repository initialized".to_string(), false));
                self.refresh_git(cx);
            }
            Err(err) => self.git_feedback = Some((err, true)),
        }
        cx.notify();
    }

    pub(super) fn show_git_diff(
        &mut self,
        entry: &GitEntry,
        staged: bool,
        window: &mut gpui::Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(repo) = &self.git_repo {
            let text = repo.diff_file(entry, staged);
            self.git_diff = Some(GitDiffView {
                entry: entry.clone(),
                staged,
                text,
            });
            self.diff_open = true;
        }
        self.git_confirm_discard = None;
        window.focus(&self.focus_handle, cx);
        cx.notify();
    }

    /// Recomputes the open diff after the working tree changed.
    pub(super) fn reload_git_diff(&mut self) {
        let Some(view) = self.git_diff.take() else {
            return;
        };
        let list = if view.staged {
            &self.git_status.staged
        } else {
            &self.git_status.unstaged
        };
        let Some(entry) = list.iter().find(|e| e.path == view.entry.path).cloned() else {
            return;
        };
        if let Some(repo) = &self.git_repo {
            let text = repo.diff_file(&entry, view.staged);
            self.git_diff = Some(GitDiffView {
                entry,
                staged: view.staged,
                text,
            });
        }
    }

    // ───────────────────────────── rendering ─────────────────────────────

    fn git_icon_button(
        &self,
        id: impl Into<gpui::ElementId>,
        label: &'static str,
        color: gpui::Hsla,
    ) -> gpui::Stateful<Div> {
        let t = &self.theme;
        div()
            .id(id)
            .w(px(20.0))
            .h(px(20.0))
            .flex()
            .items_center()
            .justify_center()
            .flex_shrink_0()
            .cursor(CursorStyle::PointingHand)
            .text_color(color)
            .hover(|s| s.bg(hsla(t.palette_selected_bg)))
            .child(icons::icon(label, 14.0))
    }

    fn git_section_header(
        &self,
        title: String,
        actions: Vec<gpui::Stateful<Div>>,
    ) -> impl IntoElement {
        let t = &self.theme;
        let mut bar = div().flex().items_center().gap(px(2.0));
        for a in actions {
            bar = bar.child(a);
        }
        div()
            .h(px(26.0))
            .px(px(10.0))
            .flex()
            .items_center()
            .justify_between()
            .flex_shrink_0()
            .bg(hsla(t.sidebar_bg))
            .text_size(px(11.0))
            .text_color(hsla(t.sidebar_header_fg))
            .child(title)
            .child(bar)
    }

    fn git_row(
        &self,
        cx: &Context<Self>,
        idx: usize,
        entry: &GitEntry,
        staged: bool,
    ) -> impl IntoElement {
        let t = &self.theme;
        let selected = self
            .git_diff
            .as_ref()
            .is_some_and(|d| d.staged == staged && d.entry.path == entry.path);
        let armed = !staged && self.git_confirm_discard.as_deref() == Some(entry.path.as_str());
        let color = rgb(status_color(entry.code));
        let section: &'static str = if staged { "git-staged" } else { "git-changes" };

        let row_entry = entry.clone();
        let mut dir = entry.dir_name().to_string();
        if let Some(orig) = &entry.orig_path {
            dir = format!("← {orig}");
        }

        let mut actions = div().flex().items_center().flex_shrink_0();
        if entry.code != 'D' {
            let open_path = self.git_repo.as_ref().map(|r| r.root().join(&entry.path));
            actions = actions.child(
                self.git_icon_button(
                    (section, 10_000 + idx),
                    icons::GO_TO_FILE,
                    hsla(t.sidebar_fg),
                )
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |this, _e, w, cx| {
                        cx.stop_propagation();
                        if let Some(path) = open_path.clone() {
                            this.open_or_focus_file(path, w, cx);
                        }
                    }),
                ),
            );
        }
        if staged {
            let e = entry.clone();
            actions = actions.child(
                self.git_icon_button((section, 20_000 + idx), icons::REMOVE, hsla(t.sidebar_fg))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, _e, _w, cx| {
                            cx.stop_propagation();
                            this.git_unstage_entry(&e, cx);
                        }),
                    ),
            );
        } else {
            let discard_entry = entry.clone();
            let stage_entry = entry.clone();
            let discard_btn = if armed {
                div()
                    .id((section, 30_000 + idx))
                    .h(px(20.0))
                    .px(px(6.0))
                    .flex()
                    .items_center()
                    .cursor(CursorStyle::PointingHand)
                    .bg(rgb(0xa1260d))
                    .text_size(px(11.0))
                    .text_color(rgb(0xffffff))
                    .child("Discard?")
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, _e, _w, cx| {
                            cx.stop_propagation();
                            this.git_discard_entry(&discard_entry, cx);
                        }),
                    )
            } else {
                self.git_icon_button((section, 30_000 + idx), icons::DISCARD, hsla(t.sidebar_fg))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, _e, _w, cx| {
                            cx.stop_propagation();
                            this.git_discard_entry(&discard_entry, cx);
                        }),
                    )
            };
            actions = actions.child(discard_btn).child(
                self.git_icon_button((section, 20_000 + idx), icons::ADD, rgb(0x89d185).into())
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, _e, _w, cx| {
                            cx.stop_propagation();
                            this.git_stage_entry(&stage_entry, cx);
                        }),
                    ),
            );
        }

        div()
            .id((section, idx))
            .h(px(24.0))
            .pl(px(12.0))
            .pr(px(6.0))
            .flex()
            .items_center()
            .gap(px(8.0))
            .flex_shrink_0()
            .cursor(CursorStyle::PointingHand)
            .bg(if selected {
                hsla(t.palette_selected_bg)
            } else {
                hsla(t.sidebar_bg)
            })
            .hover(|s| s.bg(hsla(t.current_line_bg)))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, _e, w, cx| {
                    this.show_git_diff(&row_entry, staged, w, cx);
                }),
            )
            .child(
                div()
                    .w(px(12.0))
                    .flex_shrink_0()
                    .text_size(px(11.0))
                    .text_color(color)
                    .child(entry.code.to_string()),
            )
            .child(
                div()
                    .flex_1()
                    .flex()
                    .items_center()
                    .gap(px(6.0))
                    .overflow_hidden()
                    .whitespace_nowrap()
                    .child(
                        div()
                            .flex_shrink_0()
                            .text_size(px(13.0))
                            .child(entry.file_name().to_string()),
                    )
                    .child(
                        div()
                            .text_size(px(11.0))
                            .text_color(hsla(t.muted_fg))
                            .child(dir),
                    ),
            )
            .child(actions)
    }

    pub(super) fn render_diff_editor(&self, cx: &Context<Self>) -> Div {
        let t = &self.theme;
        let Some(view) = &self.git_diff else {
            return div().size_full();
        };

        let mut body = div()
            .id("diff-scroll")
            .flex_1()
            .w_full()
            .flex()
            .flex_col()
            .overflow_y_scroll()
            .font_family("monospace")
            .text_size(px(12.0))
            .text_color(hsla(t.editor_fg))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _e, w, cx| {
                    this.input_focus = InputFocus::Editor;
                    w.focus(&this.focus_handle, cx);
                }),
            );

        if view.text.trim().is_empty() {
            body = body.child(
                div()
                    .p(px(8.0))
                    .text_color(hsla(t.muted_fg))
                    .child("No textual changes to show."),
            );
        } else {
            for (idx, row) in side_by_side_diff(&view.text).into_iter().enumerate() {
                if row.kind == DiffKind::Hunk {
                    body = body.child(
                        div()
                            .id(("diff-hunk", idx))
                            .w_full()
                            .px(px(8.0))
                            .py(px(2.0))
                            .flex_shrink_0()
                            .text_color(rgb(0x569cd6))
                            .child(row.header),
                    );
                    continue;
                }

                let old_no = row
                    .old
                    .as_ref()
                    .map(|c| c.line_no.to_string())
                    .unwrap_or_default();
                let old_text = row.old.as_ref().map(|c| c.text.clone()).unwrap_or_default();
                let new_no = row
                    .new
                    .as_ref()
                    .map(|c| c.line_no.to_string())
                    .unwrap_or_default();
                let new_text = row.new.as_ref().map(|c| c.text.clone()).unwrap_or_default();

                let mut left = div()
                    .flex()
                    .flex_1()
                    .flex_row()
                    .h(px(18.0))
                    .flex_shrink_0()
                    .child(
                        div()
                            .w(px(46.0))
                            .flex_shrink_0()
                            .flex()
                            .justify_end()
                            .pr(px(6.0))
                            .text_color(hsla(t.muted_fg))
                            .child(old_no),
                    )
                    .child(
                        div()
                            .flex_1()
                            .px(px(6.0))
                            .whitespace_nowrap()
                            .child(old_text),
                    );
                if row.kind == DiffKind::Delete {
                    left = left.bg(rgb(0x4b1818));
                }

                let mut right = div()
                    .flex()
                    .flex_1()
                    .flex_row()
                    .h(px(18.0))
                    .flex_shrink_0()
                    .child(
                        div()
                            .w(px(46.0))
                            .flex_shrink_0()
                            .flex()
                            .justify_end()
                            .pr(px(6.0))
                            .text_color(hsla(t.muted_fg))
                            .child(new_no),
                    )
                    .child(
                        div()
                            .flex_1()
                            .px(px(6.0))
                            .whitespace_nowrap()
                            .child(new_text),
                    );
                if row.kind == DiffKind::Add {
                    right = right.bg(rgb(0x1f3a24));
                }

                body = body.child(
                    div()
                        .id(("diff-row", idx))
                        .w_full()
                        .flex()
                        .flex_row()
                        .h(px(18.0))
                        .flex_shrink_0()
                        .child(left)
                        .child(right),
                );
            }
        }

        div()
            .size_full()
            .flex()
            .flex_col()
            .bg(hsla(t.editor_bg))
            .child(
                div()
                    .h(px(35.0))
                    .w_full()
                    .px(px(12.0))
                    .flex()
                    .items_center()
                    .justify_between()
                    .flex_shrink_0()
                    .bg(hsla(t.tabs_bg))
                    .text_size(px(12.0))
                    .text_color(hsla(t.tab_active_fg))
                    .child(format!(
                        "{} · {}{}",
                        view.entry.file_name(),
                        status_label(view.entry.code),
                        if view.staged {
                            " (Index)"
                        } else {
                            " (Working Tree)"
                        }
                    ))
                    .child(
                        div()
                            .id("diff-close")
                            .w(px(22.0))
                            .h(px(22.0))
                            .flex()
                            .items_center()
                            .justify_center()
                            .cursor(CursorStyle::PointingHand)
                            .text_size(px(14.0))
                            .text_color(hsla(t.muted_fg))
                            .hover(|s| s.bg(hsla(t.palette_selected_bg)))
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(|this, _e, w, cx| {
                                    this.diff_open = false;
                                    w.focus(&this.focus_handle, cx);
                                    cx.notify();
                                }),
                            )
                            .child("×"),
                    ),
            )
            .child(body)
    }

    pub(super) fn render_right_sidebar(&self, cx: &Context<Self>) -> Div {
        let t = &self.theme;
        let mut panel = div()
            .w(px(self.right_width))
            .h_full()
            .flex_shrink_0()
            .flex()
            .flex_col()
            .bg(hsla(t.sidebar_bg))
            .text_color(hsla(t.sidebar_fg))
            .overflow_hidden()
            .child(
                div()
                    .h(px(TABS_BAR_HEIGHT))
                    .px(px(12.0))
                    .flex()
                    .items_center()
                    .justify_between()
                    .flex_shrink_0()
                    .text_size(px(11.0))
                    .text_color(hsla(t.sidebar_header_fg))
                    .child("SOURCE CONTROL")
                    .child(
                        self.git_icon_button("git-refresh", icons::REFRESH, hsla(t.sidebar_fg))
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(|this, _e, _w, cx| {
                                    this.git_feedback = None;
                                    this.refresh_git(cx);
                                    cx.notify();
                                }),
                            ),
                    ),
            );

        if self.git_repo.is_none() {
            return panel
                .child(
                    div()
                        .px(px(14.0))
                        .py(px(8.0))
                        .text_size(px(12.0))
                        .text_color(hsla(t.muted_fg))
                        .child("The open folder is not a Git repository."),
                )
                .child(
                    div()
                        .id("git-init")
                        .mx(px(14.0))
                        .mt(px(6.0))
                        .h(px(28.0))
                        .flex()
                        .items_center()
                        .justify_center()
                        .cursor(CursorStyle::PointingHand)
                        .bg(hsla(t.status_bar_bg))
                        .text_color(hsla(t.status_bar_fg))
                        .text_size(px(12.0))
                        .hover(|s| s.opacity(0.85))
                        .child("Initialize Repository")
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(|this, _e, _w, cx| this.git_init(cx)),
                        ),
                )
                .children(self.git_feedback.as_ref().map(|(msg, is_err)| {
                    div()
                        .px(px(14.0))
                        .py(px(6.0))
                        .text_size(px(11.0))
                        .text_color(if *is_err {
                            rgb(0xf48771)
                        } else {
                            rgb(0x89d185)
                        })
                        .child(msg.clone())
                }));
        }

        let status = &self.git_status;
        let sync = match (status.ahead, status.behind) {
            (0, 0) => String::new(),
            (a, b) => format!("   ↑{a} ↓{b}"),
        };
        panel = panel.child(
            div()
                .px(px(12.0))
                .pb(px(6.0))
                .flex_shrink_0()
                .text_size(px(12.0))
                .text_color(hsla(t.muted_fg))
                .child(format!("⎇ {}{sync}", status.branch)),
        );

        // Commit box
        let commit_focused = self.input_focus == InputFocus::GitCommit;
        let commit_display = if self.git_commit_msg.is_empty() && !commit_focused {
            "Message (Ctrl+Enter to commit)".to_string()
        } else if commit_focused {
            format!("{}|", self.git_commit_msg)
        } else {
            self.git_commit_msg.clone()
        };
        panel = panel.child(
            div()
                .id("git-commit-input")
                .mx(px(10.0))
                .mb(px(6.0))
                .px(px(8.0))
                .py(px(6.0))
                .min_h(px(34.0))
                .flex_shrink_0()
                .bg(hsla(t.palette_input_bg))
                .border_1()
                .border_color(if commit_focused {
                    hsla(t.tab_active_top_border)
                } else {
                    hsla(t.panel_border)
                })
                .text_size(px(12.0))
                .text_color(if self.git_commit_msg.is_empty() && !commit_focused {
                    hsla(t.muted_fg)
                } else {
                    hsla(t.editor_fg)
                })
                .cursor(CursorStyle::IBeam)
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|this, _e, w, cx| {
                        this.input_focus = InputFocus::GitCommit;
                        w.focus(&this.focus_handle, cx);
                        cx.notify();
                    }),
                )
                .child(commit_display),
        );

        let (commit_label, can_commit) = if !status.staged.is_empty() {
            (format!("✓ Commit ({})", status.staged.len()), true)
        } else if !status.unstaged.is_empty() {
            ("✓ Commit All".to_string(), true)
        } else {
            ("Nothing to commit".to_string(), false)
        };
        let can_commit = can_commit && !self.git_commit_msg.trim().is_empty();
        panel = panel.child(
            div()
                .id("git-commit-btn")
                .mx(px(10.0))
                .mb(px(8.0))
                .h(px(28.0))
                .flex()
                .items_center()
                .justify_center()
                .flex_shrink_0()
                .cursor(if can_commit {
                    CursorStyle::PointingHand
                } else {
                    CursorStyle::OperationNotAllowed
                })
                .bg(hsla(t.status_bar_bg))
                .opacity(if can_commit { 1.0 } else { 0.5 })
                .text_color(hsla(t.status_bar_fg))
                .text_size(px(12.0))
                .hover(|s| s.opacity(0.85))
                .child(commit_label)
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|this, _e, _w, cx| this.commit_git(cx)),
                ),
        );

        if let Some((msg, is_err)) = &self.git_feedback {
            panel = panel.child(
                div()
                    .mx(px(10.0))
                    .mb(px(6.0))
                    .px(px(8.0))
                    .py(px(4.0))
                    .flex_shrink_0()
                    .border_l_2()
                    .border_color(if *is_err {
                        rgb(0xf48771)
                    } else {
                        rgb(0x89d185)
                    })
                    .text_size(px(11.0))
                    .text_color(if *is_err {
                        rgb(0xf48771)
                    } else {
                        rgb(0x89d185)
                    })
                    .child(msg.clone()),
            );
        }

        // Lists
        let mut list = div()
            .id("git-list")
            .flex_1()
            .w_full()
            .flex()
            .flex_col()
            .overflow_y_scroll();

        if status.is_clean() {
            list = list.child(
                div()
                    .px(px(14.0))
                    .py(px(10.0))
                    .text_size(px(12.0))
                    .text_color(hsla(t.muted_fg))
                    .child("No changes. Working tree clean."),
            );
        }

        if !status.staged.is_empty() {
            let unstage_all = self
                .git_icon_button("git-unstage-all", icons::REMOVE, hsla(t.sidebar_fg))
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|this, _e, _w, cx| this.git_unstage_all(cx)),
                );
            list = list.child(self.git_section_header(
                format!("STAGED CHANGES ({})", status.staged.len()),
                vec![unstage_all],
            ));
            for (idx, entry) in status.staged.iter().enumerate() {
                list = list.child(self.git_row(cx, idx, entry, true));
            }
        }

        if !status.unstaged.is_empty() {
            let stage_all = self
                .git_icon_button("git-stage-all", icons::ADD, rgb(0x89d185).into())
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|this, _e, _w, cx| this.git_stage_all(cx)),
                );
            list = list.child(self.git_section_header(
                format!("CHANGES ({})", status.unstaged.len()),
                vec![stage_all],
            ));
            for (idx, entry) in status.unstaged.iter().enumerate() {
                list = list.child(self.git_row(cx, idx, entry, false));
            }
        }

        panel = panel.child(list);
        panel
    }
}
