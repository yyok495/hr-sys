//! 备份与恢复页：手动备份、查看全部备份、用一份备份恢复数据。
//!
//! 备份文件里有员工的身份证号、金额等敏感数据，页面提醒妥善存放。恢复会用备份覆盖现在的
//! 全部数据，所以先二次确认并写明影响范围；恢复之前程序自动把现在的数据另存一份
//! （服务层负责），那一份没做成就不恢复。

use std::path::PathBuf;
use std::sync::Arc;

use gpui_kit::component::button::ButtonVariants as _;
use gpui_kit::component::table::{TableEvent, TableState};
use gpui_kit::component::{ActiveTheme, Disableable, StyledExt};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, App, Context, Entity, IntoElement, ParentElement, PathPromptOptions, Render,
    Styled, Window, div, px,
};

use hr_app::{BackupInfo, HrService, backup};

use crate::grid::{self, GridCell, GridColumn, GridTable};
use crate::metrics::standard_button;
use crate::support::{self, DataHub, confirm};
use crate::table_fit;
use crate::widgets;

const COLUMNS: [GridColumn; 4] = [
    GridColumn::new("time", "备份时间", 200.),
    GridColumn::new("kind", "类型", 190.),
    GridColumn::new("file", "文件名", 300.),
    GridColumn::right("size", "大小", 100.),
];

/// 备份文件名里的时间：`manual-20261219-090507-2.db` → `2026-12-19 09:05:07`。
fn time_of(name: &str) -> String {
    let digits: String = name
        .chars()
        .filter(|ch| ch.is_ascii_digit())
        .take(14)
        .collect();
    match digits.len() {
        14 => format!(
            "{}-{}-{} {}:{}:{}",
            &digits[0..4],
            &digits[4..6],
            &digits[6..8],
            &digits[8..10],
            &digits[10..12],
            &digits[12..14]
        ),
        8 => format!("{}-{}-{}", &digits[0..4], &digits[4..6], &digits[6..8]),
        _ => name.to_string(),
    }
}

/// 这份备份是什么时候、因为什么做的。
fn kind_label(name: &str) -> &'static str {
    if name.starts_with(backup::PREFIX_MANUAL) {
        "手动备份"
    } else if name.starts_with(backup::PREFIX_BEFORE_RESTORE) {
        "恢复前自动备份"
    } else if name.starts_with(backup::PREFIX_BEFORE_IMPORT) {
        "导入前自动备份"
    } else if name.starts_with(backup::PREFIX_BEFORE_MERGE) {
        "合并前自动备份"
    } else if name.starts_with(backup::PREFIX_PRE_MIGRATE) {
        "升级数据结构前自动备份"
    } else {
        "启动时自动备份"
    }
}

fn size_text(bytes: u64) -> String {
    let kb = bytes / 1024;
    if kb < 1024 {
        format!("{kb} KB")
    } else {
        format!("{:.1} MB", kb as f64 / 1024.)
    }
}

/// 备份与恢复页。
pub struct BackupPage {
    service: Arc<HrService>,
    hub: Entity<DataHub>,
    database_path: String,
    backup_dir: String,
    /// 备份保留份数（系统参数），只用来显示。
    keep: String,
    backups: Vec<BackupInfo>,
    /// 表里选中的那一行。
    selected: Option<usize>,
    load_error: Option<String>,
    table: Entity<TableState<GridTable>>,
}

impl BackupPage {
    pub fn new(
        service: Arc<HrService>,
        hub: &Entity<DataHub>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let table = grid::new_table(COLUMNS.to_vec(), true, window, cx);
        cx.subscribe_in(&table, window, |this, _, event: &TableEvent, _, cx| {
            this.on_table_event(event, cx);
        })
        .detach();
        // 备份、导入、合并、恢复之后都会多出备份文件，切回这一页时要是新的
        cx.observe_in(hub, window, |this, _, window, cx| this.reload(window, cx))
            .detach();
        let mut page = Self {
            service,
            hub: hub.clone(),
            database_path: String::new(),
            backup_dir: String::new(),
            keep: String::new(),
            backups: Vec::new(),
            selected: None,
            load_error: None,
            table,
        };
        page.reload(window, cx);
        page
    }

    /// 重新取数：数据文件和备份目录的位置、保留份数、备份列表。
    fn reload(&mut self, _: &mut Window, cx: &mut Context<Self>) {
        let loaded = self
            .service
            .backup_directory()
            .and_then(|dir| self.service.backups().map(|backups| (dir, backups)))
            .and_then(|(dir, backups)| {
                Ok((
                    dir,
                    backups,
                    self.service
                        .parameters()?
                        .into_iter()
                        .find(|parameter| parameter.key == "backup.keep")
                        .map_or_else(String::new, |parameter| parameter.value),
                ))
            });
        match loaded {
            Ok((dir, backups, keep)) => {
                self.load_error = None;
                self.database_path = self.service.database_path().display().to_string();
                self.backup_dir = dir.display().to_string();
                self.keep = keep;
                self.backups = backups;
                self.selected = None;
                let rows: Vec<Vec<GridCell>> = self
                    .backups
                    .iter()
                    .map(|backup| {
                        vec![
                            GridCell::Number(time_of(&backup.name)),
                            GridCell::text(kind_label(&backup.name)),
                            GridCell::Mono(backup.name.clone()),
                            GridCell::Number(size_text(backup.size)),
                        ]
                    })
                    .collect();
                grid::show_rows(&self.table, rows, cx);
            }
            Err(error) => self.load_error = Some(error.to_string()),
        }
        cx.notify();
    }

    fn on_table_event(&mut self, event: &TableEvent, cx: &mut Context<Self>) {
        match event {
            TableEvent::SelectRow(row_ix) => {
                self.selected = Some(*row_ix);
                cx.notify();
            }
            // 使用者拖完了列边界：记住新的宽度，之后窗口变宽变窄都按它来分配
            TableEvent::ColumnWidthsChanged(widths) => {
                table_fit::after_column_resize(&self.table, widths, cx);
            }
            _ => {}
        }
    }

    /// 立即做一次手动备份，放在备份目录里。
    pub fn backup_now(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        match self.service.backup_now(None) {
            Ok(path) => {
                self.after_change(window, cx);
                support::success(format!("已备份到 {}", path.display()), window, cx);
            }
            Err(error) => support::failure(error.to_string(), window, cx),
        }
    }

    /// 另存一份到别的位置（例如 U 盘）。系统弹出选择文件夹的对话框，选好后备份在后台做。
    pub fn backup_elsewhere(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let receiver = cx.prompt_for_paths(PathPromptOptions {
            files: false,
            directories: true,
            multiple: false,
            prompt: Some("选择存放备份的文件夹（例如 U 盘）".into()),
        });
        let service = Arc::clone(&self.service);
        cx.spawn_in(window, async move |this, cx| {
            // 取消选择、或者打不开选择框时什么都不做
            let Ok(Ok(Some(mut paths))) = receiver.await else {
                return;
            };
            let Some(dir) = paths.pop() else {
                return;
            };
            // 备份放到后台线程做，数据大的时候不卡界面
            let result = cx
                .background_executor()
                .spawn(async move { service.backup_now(Some(&dir)) })
                .await;
            let _ = this.update_in(cx, move |page, window, cx| {
                page.backup_elsewhere_done(result, window, cx)
            });
        })
        .detach();
    }

    fn backup_elsewhere_done(
        &mut self,
        result: Result<PathBuf, hr_app::AppError>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match result {
            Ok(path) => support::success(format!("已另存备份到 {}", path.display()), window, cx),
            Err(error) => support::failure(error.to_string(), window, cx),
        }
    }

    /// 选中的那份备份；没选中时提示。
    fn selected_backup(&self, window: &mut Window, cx: &mut App) -> Option<BackupInfo> {
        match self.selected.and_then(|ix| self.backups.get(ix)) {
            Some(backup) => Some(backup.clone()),
            None => {
                support::warn("请先在列表里单击要恢复的那一份备份", window, cx);
                None
            }
        }
    }

    /// 用选中的备份恢复数据：先二次确认并写明影响范围。
    pub fn restore(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(backup) = self.selected_backup(window, cx) else {
            return;
        };
        let page = cx.entity();
        let name = backup.name.clone();
        confirm(
            "用备份恢复数据？",
            vec![
                format!("将用「{name}」（{}）覆盖现在的全部数据。", time_of(&name)),
                "恢复之前，程序会先把现在的数据自动另存一份；需要时可以用它再恢复回来。"
                    .to_string(),
                "程序启动后的操作需要重新打开页面才是恢复后的内容。".to_string(),
            ],
            "确认恢复",
            true,
            move |window, cx| {
                page.update(cx, |page, cx| page.restore_now(window, cx));
            },
            window,
            cx,
        );
    }

    fn restore_now(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(backup) = self.selected.and_then(|ix| self.backups.get(ix).cloned()) else {
            return;
        };
        match self.service.restore_backup(&backup.path) {
            Ok(safety) => {
                self.after_change(window, cx);
                support::success(
                    format!(
                        "已用备份恢复数据。恢复之前的数据另存为 {}",
                        safety.display()
                    ),
                    window,
                    cx,
                );
            }
            Err(error) => support::failure(error.to_string(), window, cx),
        }
    }

    /// 备份列表（界面测试用）。
    pub fn backups(&self) -> &[BackupInfo] {
        &self.backups
    }

    /// 选中的那一份备份的文件名（界面测试用）。
    pub fn selected_name(&self) -> Option<String> {
        self.selected
            .and_then(|ix| self.backups.get(ix))
            .map(|backup| backup.name.clone())
    }

    /// 直接按文件名选中一份备份（界面测试用）。
    pub fn select_named(&mut self, name: &str, cx: &mut Context<Self>) {
        self.selected = self.backups.iter().position(|backup| backup.name == name);
        cx.notify();
    }

    /// 改了数据之后：登记变更、自己马上重新取数。
    fn after_change(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.hub.update(cx, |hub, cx| hub.touch(cx));
        self.reload(window, cx);
    }

    fn render_locations(&self, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme().clone();
        let line = |label: &'static str, value: &str| {
            div()
                .h_flex()
                .items_start()
                .gap_3()
                .child(
                    div()
                        .w(px(96.))
                        .flex_shrink_0()
                        .text_sm()
                        .text_color(theme.muted_foreground)
                        .child(label),
                )
                .child(div().text_sm().child(value.to_string()))
        };
        widgets::card(cx)
            .flex_shrink_0()
            .child(widgets::card_header_actions(
                "现在的位置",
                None,
                div()
                    .h_flex()
                    .items_center()
                    .gap_2()
                    .child(
                        standard_button("backup-elsewhere")
                            .label("另存一份到别处…")
                            .tooltip("备份到 U 盘或别的磁盘，防止单块硬盘损坏")
                            .on_click(
                                cx.listener(|this, _, window, cx| {
                                    this.backup_elsewhere(window, cx)
                                }),
                            ),
                    )
                    .child(
                        standard_button("backup-now")
                            .primary()
                            .label("立即备份")
                            .on_click(
                                cx.listener(|this, _, window, cx| this.backup_now(window, cx)),
                            ),
                    ),
                cx,
            ))
            .child(
                div()
                    .v_flex()
                    .gap_2()
                    .px_4()
                    .pb_4()
                    .child(line("数据文件", &self.database_path))
                    .child(line("备份目录", &self.backup_dir))
                    .child(line(
                        "保留份数",
                        &format!(
                            "{}（在「系统参数」里修改；手动备份不会被自动清理）",
                            self.keep
                        ),
                    )),
            )
            .into_any_element()
    }

    fn render_list(&self, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme().clone();
        widgets::card(cx)
            .flex_1()
            .min_h_0()
            .child(widgets::card_header_actions(
                "备份列表",
                Some(format!("共 {} 份，新的在前", self.backups.len()).into()),
                div().h_flex().items_center().gap_2().child(
                    standard_button("backup-restore")
                        .danger()
                        .label("用选中的备份恢复…")
                        .disabled(self.selected.is_none())
                        .on_click(cx.listener(|this, _, window, cx| this.restore(window, cx))),
                ),
                cx,
            ))
            .when_some(self.load_error.clone(), |card, error| {
                card.child(widgets::error_banner(&error, cx))
            })
            .when(self.backups.is_empty() && self.load_error.is_none(), |card| {
                card.child(div().flex_1().child(widgets::nothing_here(
                    "还没有备份。点右上角的「立即备份」做一份；程序每次启动、导入、合并、恢复之前也会自动备份。",
                    cx,
                )))
            })
            .when(!self.backups.is_empty(), |card| {
                card.child(grid::host(&self.table, &cx.entity()))
            })
            .child(
                div()
                    .flex_shrink_0()
                    .px_4()
                    .py_2()
                    .text_xs()
                    .text_color(theme.muted_foreground)
                    .child("备份文件里有员工的身份证号、联系方式、金额等敏感数据，请存放在只有相关人员能接触到的地方；用 U 盘另存后妥善保管。"),
            )
            .into_any_element()
    }
}

impl Render for BackupPage {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .v_flex()
            .size_full()
            .gap_4()
            .child(widgets::page_header(
                "备份与恢复",
                "程序启动、导入、合并、恢复之前都会自动备份数据；这里可以手动再备一份，或者用一份备份把数据恢复回去。",
                cx,
            ))
            .child(self.render_locations(cx))
            .child(self.render_list(cx))
    }
}
