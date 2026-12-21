//! 操作日志页：谁、何时、做了什么。日志里不保存敏感值本身。
//!
//! 最新的在最上面。可以按操作类型筛选、按说明里的关键字查找、按日期范围筛选；
//! 一次取回最近的一批，需要更早的记录时点"加载更早的记录"。

use std::collections::HashMap;
use std::sync::Arc;

use gpui_kit::component::input::{InputEvent, InputState};
use gpui_kit::component::select::{Select, SelectEvent, SelectState};
use gpui_kit::component::table::{TableEvent, TableState};
use gpui_kit::component::{ActiveTheme, Disableable, IndexPath, StyledExt};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, App, AppContext, Context, Entity, IntoElement, ParentElement, Render, Styled,
    Window, div, px,
};

use hr_app::HrService;
use hr_domain::model::AuditEntry;
use hr_domain::model::codes;

use crate::grid::{self, GridCell, GridColumn, GridTable, TagKind};
use crate::metrics::{CONTROL_HEIGHT, standard_button, standard_input};
use crate::support::{DataHub, DateFieldState, date_control};
use crate::table_fit;
use crate::widgets;

/// 一次取回多少条日志。
const PAGE_SIZE: u32 = 200;
/// 筛选下拉的第 0 项：不限。
const ALL_OPTION: &str = "全部操作";

const COLUMNS: [GridColumn; 5] = [
    GridColumn::right("acted_at", "时间", 160.),
    GridColumn::new("actor", "操作人", 110.),
    GridColumn::new("action", "操作", 110.),
    GridColumn::new("entity", "对象", 110.),
    GridColumn::new("summary", "做了什么", 460.),
];

const ACTION_WIDTH: gpui_kit::Pixels = px(150.);
const KEYWORD_WIDTH: gpui_kit::Pixels = px(220.);
/// 日期栏的宽度：输入框加右边的日历按钮。
const DATE_WIDTH: gpui_kit::Pixels = px(170.);

/// 操作日志的对象种类在界面上的说法。
fn entity_label(entity_type: &str) -> String {
    let label = match entity_type {
        "employee" => "员工",
        "contract" => "劳动合同",
        "education" => "教育背景",
        "qualification" => "职称资格",
        "assessment" => "年度考核",
        "departure" => "离职",
        "early_retirement" => "内退",
        "unit" => "单位",
        "department" => "部门",
        "position" => "职务",
        "job_grade" => "职级",
        "dict_type" | "dict_item" => "数据字典",
        "parameter" => "系统参数",
        "import" => "导入",
        "backup" => "备份",
        "roster" => "花名册",
        other => other,
    };
    label.to_string()
}

/// 操作在表里用标签显示，每一行都有，一行扫下来就能挑出要留意的那几类：
/// 不可逆的（作废、恢复）红色实心，查看了敏感信息的橙色实心，导入 / 导出 / 备份柔和的提示色，
/// 登记柔和的成功色，其余（修改、状态变动、字典和参数维护）中性的次要标签。
fn action_cell(action: &str, name: &str) -> GridCell {
    let kind = match action {
        codes::audit::VOID | codes::audit::RESTORE => TagKind::Danger,
        codes::audit::VIEW_SENSITIVE => TagKind::Warning,
        codes::audit::IMPORT | codes::audit::EXPORT | codes::audit::BACKUP => TagKind::Info,
        codes::audit::REGISTER => TagKind::Success,
        _ => TagKind::Neutral,
    };
    GridCell::Tag(kind, name.to_string())
}

/// 时间文字里的日期部分（`YYYY-MM-DD`）；不够长时是空串。
fn day_of(text: &str) -> &str {
    text.get(..10).unwrap_or("")
}

/// 日期范围的界限是不是 `YYYY-MM-DD`；不是就当没填。
fn valid_day(text: &str) -> bool {
    matches!(
        hr_domain::dates::parse_date_text(text.trim()),
        Some(hr_domain::dates::ParsedDate::Day(_))
    )
}

/// 操作日志页。
pub struct AuditLogPage {
    service: Arc<HrService>,
    /// 已经取回来的日志，新的在前。
    loaded: Vec<AuditEntry>,
    /// 筛选后显示在表里的那些，下标与表里的行一致。
    shown: Vec<AuditEntry>,
    action_names: HashMap<String, String>,
    /// 最近的日志是否还有没取回来的。
    has_more: bool,
    load_error: Option<String>,
    action: Entity<SelectState<Vec<String>>>,
    keyword: Entity<InputState>,
    /// 日期范围。能直接输入，也能点日历选（同花名册的截止日）。
    from: Entity<DateFieldState>,
    to: Entity<DateFieldState>,
    table: Entity<TableState<GridTable>>,
}

impl AuditLogPage {
    pub fn new(
        service: Arc<HrService>,
        hub: &Entity<DataHub>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let table = grid::new_table(COLUMNS.to_vec(), false, window, cx);
        cx.subscribe_in(&table, window, |this, _, event: &TableEvent, _, cx| {
            this.on_table_event(event, cx);
        })
        .detach();
        let action = cx.new(|cx| {
            SelectState::new(
                vec![ALL_OPTION.to_string()],
                Some(IndexPath::new(0)),
                window,
                cx,
            )
        });
        let keyword = cx.new(|cx| InputState::new(window, cx).placeholder("说明里包含的文字"));
        // 日期范围平时留空（不限）；填错了当没填，不报错打断筛选
        let from = cx.new(|cx| {
            let input = cx.new(|cx| InputState::new(window, cx).placeholder("不限"));
            DateFieldState::wrap(input)
        });
        let to = cx.new(|cx| {
            let input = cx.new(|cx| InputState::new(window, cx).placeholder("不限"));
            DateFieldState::wrap(input)
        });
        cx.subscribe_in(
            &action,
            window,
            |this, _, _: &SelectEvent<Vec<String>>, _, cx| {
                this.apply_filters(cx);
            },
        )
        .detach();
        let mut text_inputs = vec![keyword.clone()];
        // 日期栏包着原来的文字输入框，输入事件还是从里面的输入框来
        for state in [&from, &to] {
            text_inputs.push(state.read(cx).input().clone());
        }
        for state in text_inputs {
            cx.subscribe_in(&state, window, |this, _, _: &InputEvent, _, cx| {
                this.apply_filters(cx);
            })
            .detach();
        }
        // 任何页面做了操作都会写日志，切回这一页时要是新的
        cx.observe(hub, |this, _, cx| this.reload(cx)).detach();

        let mut page = Self {
            service,
            loaded: Vec::new(),
            shown: Vec::new(),
            action_names: HashMap::new(),
            has_more: false,
            load_error: None,
            action,
            keyword,
            from,
            to,
            table,
        };
        page.load_action_names(window, cx);
        page.reload(cx);
        page
    }

    /// 读操作类型的名称，摆进筛选下拉。只在建页面时做一次：这些名称来自系统内置的字典，不会变。
    fn load_action_names(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Ok(names) = self.service.action_names() else {
            return;
        };
        self.action_names = names.iter().cloned().collect();
        let options: Vec<String> = std::iter::once(ALL_OPTION.to_string())
            .chain(names.iter().map(|(_, name)| name.clone()))
            .collect();
        self.action.update(cx, |select, cx| {
            select.set_items(options, window, cx);
            if select.selected_value().is_none() {
                select.set_selected_value(&ALL_OPTION.to_string(), window, cx);
            }
        });
    }

    /// 重新取数：最近的一批日志。切到这一页、或别的页面改了数据时调用。
    pub fn reload(&mut self, cx: &mut Context<Self>) {
        match self.service.audit_log(None, PAGE_SIZE) {
            Ok(entries) => {
                self.load_error = None;
                self.has_more = entries.len() == PAGE_SIZE as usize;
                self.loaded = entries;
            }
            Err(error) => self.load_error = Some(error.to_string()),
        }
        self.apply_filters(cx);
    }

    /// 把取回来的日志按筛选条件摆进表里。
    fn apply_filters(&mut self, cx: &mut Context<Self>) {
        let wanted_action = self
            .action
            .read(cx)
            .selected_value()
            .filter(|name| name.as_str() != ALL_OPTION)
            .and_then(|name| {
                self.action_names
                    .iter()
                    .find(|(_, label)| *label == name.as_str())
                    .map(|(code, _)| code.clone())
            });
        let keyword = self.keyword.read(cx).value().trim().to_lowercase();
        let (from, to) = (self.start_day_text(cx), self.end_day_text(cx));
        self.shown = self
            .loaded
            .iter()
            .filter(|entry| {
                wanted_action
                    .as_ref()
                    .is_none_or(|code| entry.action == *code)
            })
            .filter(|entry| keyword.is_empty() || entry.summary.to_lowercase().contains(&keyword))
            .filter(|entry| !valid_day(&from) || day_of(&entry.acted_at) >= from.as_str())
            .filter(|entry| !valid_day(&to) || day_of(&entry.acted_at) <= to.as_str())
            .cloned()
            .collect();
        let rows: Vec<Vec<GridCell>> = self
            .shown
            .iter()
            .map(|entry| {
                let action_name = self
                    .action_names
                    .get(&entry.action)
                    .cloned()
                    .unwrap_or_else(|| entry.action.clone());
                vec![
                    GridCell::Mono(entry.acted_at.clone()),
                    GridCell::text(entry.actor.clone()),
                    action_cell(&entry.action, &action_name),
                    GridCell::text(entity_label(&entry.entity_type)),
                    GridCell::text(entry.summary.clone()),
                ]
            })
            .collect();
        grid::show_rows(&self.table, rows, cx);
        cx.notify();
    }

    /// 再取一批更早的日志（点"加载更早的记录"）。
    pub fn load_older(&mut self, cx: &mut Context<Self>) {
        let Some(oldest) = self.loaded.last().map(|entry| entry.id) else {
            return;
        };
        match self.service.audit_log(Some(oldest), PAGE_SIZE) {
            Ok(entries) => {
                self.has_more = entries.len() == PAGE_SIZE as usize;
                self.loaded.extend(entries);
                self.apply_filters(cx);
            }
            Err(error) => self.load_error = Some(error.to_string()),
        }
        cx.notify();
    }

    /// 按关键字筛选（界面测试用）。
    pub fn search(&mut self, keyword: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.keyword
            .update(cx, |input, cx| input.set_value(keyword, window, cx));
        self.apply_filters(cx);
    }

    /// 此刻显示在表里的日志（界面测试用）。
    pub fn shown(&self) -> &[AuditEntry] {
        &self.shown
    }

    fn on_table_event(&mut self, event: &TableEvent, cx: &mut Context<Self>) {
        // 使用者拖完了列边界：记住新的宽度，之后窗口变宽变窄都按它来分配
        if let TableEvent::ColumnWidthsChanged(widths) = event {
            table_fit::after_column_resize(&self.table, widths, cx);
        }
    }

    /// 日期范围筛选栏里写的字（界面测试用）。
    pub fn date_range_text(&self, cx: &App) -> (String, String) {
        (self.start_day_text(cx), self.end_day_text(cx))
    }

    /// "开始日期"栏里的字。
    fn start_day_text(&self, cx: &App) -> String {
        self.from
            .read(cx)
            .input()
            .read(cx)
            .value()
            .trim()
            .to_string()
    }

    /// "结束日期"栏里的字。
    fn end_day_text(&self, cx: &App) -> String {
        self.to.read(cx).input().read(cx).value().trim().to_string()
    }

    fn render_filters(&self, cx: &mut Context<Self>) -> AnyElement {
        div()
            .h_flex()
            .items_end()
            .gap_3()
            .px_4()
            .pb_3()
            .flex_shrink_0()
            .child(widgets::field(
                "操作",
                div()
                    .w(ACTION_WIDTH)
                    .child(Select::new(&self.action).h(CONTROL_HEIGHT)),
                cx,
            ))
            .child(widgets::field(
                "关键字",
                div()
                    .w(KEYWORD_WIDTH)
                    .child(standard_input(&self.keyword).id("audit-keyword")),
                cx,
            ))
            .child(widgets::field(
                "开始日期",
                div()
                    .w(DATE_WIDTH)
                    .child(date_control("audit-from", &self.from, false, cx)),
                cx,
            ))
            .child(widgets::field(
                "结束日期",
                div()
                    .w(DATE_WIDTH)
                    .child(date_control("audit-to", &self.to, false, cx)),
                cx,
            ))
            .into_any_element()
    }
}

impl Render for AuditLogPage {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        let subtitle = format!(
            "已取回 {} 条，符合条件 {} 条",
            self.loaded.len(),
            self.shown.len()
        );
        div()
            .v_flex()
            .size_full()
            .gap_4()
            .child(widgets::page_header(
                "操作日志",
                "谁、何时、做了什么。登记、修改、状态变动、导入、查看敏感信息、备份和恢复都记在这里。",
                cx,
            ))
            .child(
                widgets::card(cx)
                    .flex_1()
                    .min_h_0()
                    .child(widgets::card_header("操作记录", Some(subtitle.into()), cx))
                    .child(self.render_filters(cx))
                    .when_some(self.load_error.clone(), |card, error| {
                        card.child(widgets::error_banner(&error, cx))
                    })
                    // 没有可显示的记录时给一句引导，不再画空表头
                    .when(self.shown.is_empty() && self.load_error.is_none(), |card| {
                        card.child(div().flex_1().child(widgets::nothing_here(
                            if self.loaded.is_empty() {
                                "还没有操作记录。登记员工、办理变动、导入、备份等操作都会记在这里。"
                            } else {
                                "没有符合筛选条件的记录，换个条件试试。"
                            },
                            cx,
                        )))
                    })
                    .when(!self.shown.is_empty(), |card| {
                        card.child(grid::host(&self.table, &cx.entity()))
                    })
                    .child(
                        div()
                            .h_flex()
                            .items_center()
                            .justify_between()
                            .gap_2()
                            .flex_shrink_0()
                            .px_4()
                            .py_2()
                            .border_t_1()
                            .border_color(theme.border)
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(theme.muted_foreground)
                                    .child("日志只记录做了什么，不保存身份证号、金额等敏感值本身。"),
                            )
                            .child(
                                standard_button("audit-load-older")
                                    .label("加载更早的记录")
                                    .disabled(!self.has_more)
                                    .on_click(cx.listener(|this, _, _, cx| this.load_older(cx))),
                            ),
                    ),
            )
    }
}
