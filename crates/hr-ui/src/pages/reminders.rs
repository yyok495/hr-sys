//! 到期提醒页：劳动合同到期、资格证到期、临近退休。已过期的排最前，其次是紧急的、即将到期的。
//!
//! 哪些事项要提醒、提前多少天，由系统参数决定；缓急由领域层判断。这里只负责摆出来，
//! 点一行跳到这个人的档案（合同、职称或基本信息页签）。

use std::sync::Arc;

use gpui_kit::component::select::{Select, SelectEvent, SelectState};
use gpui_kit::component::table::{TableEvent, TableState};
use gpui_kit::component::{ActiveTheme, IndexPath, StyledExt};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, AppContext, Context, Entity, IntoElement, ParentElement, Render, Styled, Window,
    div, px,
};

use hr_app::{HrService, Reminder};
use hr_domain::contract::ReminderLevel;
use hr_domain::dates;
use hr_domain::model::codes;

use crate::grid::{self, GridCell, GridColumn, GridTable, TagKind};
use crate::metrics::CONTROL_HEIGHT;
use crate::pages::DetailTab;
use crate::support::{DataHub, Go, Navigator};
use crate::table_fit;
use crate::widgets;

/// 筛选下拉里"不限"的那一项。
const ALL_OPTION: &str = "全部";

const LEVEL_WIDTH: gpui_kit::Pixels = px(150.);
const KIND_WIDTH: gpui_kit::Pixels = px(150.);

// 各列基准宽度的和要小于 1366 宽窗口里表格的实际宽度（约 1066px），否则行数少时底部多出一条横向滚动条。
// "内容"要放得下最长的一句（退休类别没设置时的估算提醒，真实窗口里 300px 会被切掉）。
const COLUMNS: [GridColumn; 8] = [
    GridColumn::new("level", "缓急", 80.),
    GridColumn::new("kind", "事项", 92.),
    GridColumn::new("name", "姓名", 84.),
    GridColumn::new("department", "部门", 104.),
    GridColumn::new("subject", "内容", 400.),
    GridColumn::right("due_on", "到期日", 110.),
    GridColumn::right("days", "还剩", 96.),
    GridColumn::new("go", "操作", 80.),
];

/// 缓急在表里的说法和颜色：红 = 已过期，橙 = 紧急，蓝 = 即将到期。
fn level_tag(level: ReminderLevel) -> (&'static str, TagKind) {
    match level {
        ReminderLevel::Expired => ("已过期", TagKind::Danger),
        ReminderLevel::Urgent => ("紧急", TagKind::Warning),
        ReminderLevel::Upcoming => ("即将到期", TagKind::Info),
    }
}

fn level_name(level: Option<ReminderLevel>) -> &'static str {
    match level {
        Some(ReminderLevel::Expired) => "已过期",
        Some(ReminderLevel::Urgent) => "紧急",
        Some(ReminderLevel::Upcoming) => "即将到期",
        None => "全部",
    }
}

fn level_of(name: &str) -> Option<ReminderLevel> {
    match name {
        "已过期" => Some(ReminderLevel::Expired),
        "紧急" => Some(ReminderLevel::Urgent),
        "即将到期" => Some(ReminderLevel::Upcoming),
        _ => None,
    }
}

/// 剩余天数：已经过了的写明过了多久。
fn days_text(days_left: i64) -> String {
    if days_left < 0 {
        format!("已过期 {} 天", -days_left)
    } else if days_left == 0 {
        "今天".to_string()
    } else {
        format!("{days_left} 天后")
    }
}

/// 点一行时打开档案的哪个页签。
fn tab_for(kind_code: &str) -> DetailTab {
    match kind_code {
        code if code == codes::reminder::CONTRACT => DetailTab::Contracts,
        code if code == codes::reminder::QUALIFICATION => DetailTab::Qualifications,
        _ => DetailTab::Basic,
    }
}

/// 到期提醒页。
pub struct RemindersPage {
    service: Arc<HrService>,
    nav: Navigator,
    /// 全部提醒，服务层已经按缓急排好。
    loaded: Vec<Reminder>,
    /// 筛选后显示在表里的那些，下标与表里的行一致。
    shown: Vec<Reminder>,
    load_error: Option<String>,
    level: Entity<SelectState<Vec<String>>>,
    kind: Entity<SelectState<Vec<String>>>,
    table: Entity<TableState<GridTable>>,
}

impl RemindersPage {
    pub fn new(
        service: Arc<HrService>,
        hub: &Entity<DataHub>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let table = grid::new_table(COLUMNS.to_vec(), true, window, cx);
        cx.subscribe_in(&table, window, |this, _, event: &TableEvent, window, cx| {
            this.on_table_event(event, window, cx);
        })
        .detach();
        let first = || Some(IndexPath::new(0));
        // 缓急下拉：全部，加上三档缓急
        let levels: Vec<String> = std::iter::once(ALL_OPTION.to_string())
            .chain(
                [
                    ReminderLevel::Expired,
                    ReminderLevel::Urgent,
                    ReminderLevel::Upcoming,
                ]
                .into_iter()
                .map(|level| level_name(Some(level)).to_string()),
            )
            .collect();
        let level = cx.new(|cx| SelectState::new(levels, first(), window, cx));
        let kind = cx.new(|cx| SelectState::new(vec![ALL_OPTION.to_string()], first(), window, cx));
        for select in [&level, &kind] {
            cx.subscribe_in(
                select,
                window,
                |this, _, _: &SelectEvent<Vec<String>>, _, cx| {
                    this.apply_filters(cx);
                },
            )
            .detach();
        }
        // 任何页面改了数据（登记了合同、办了离职……），提醒跟着变
        cx.observe_in(hub, window, |this, _, window, cx| this.reload(window, cx))
            .detach();

        let mut page = Self {
            service,
            nav: Navigator::default(),
            loaded: Vec::new(),
            shown: Vec::new(),
            load_error: None,
            level,
            kind,
            table,
        };
        page.reload(window, cx);
        page
    }

    /// 外壳建好之后登记跳转通道。
    pub fn connect_shell(&mut self, bridge: crate::support::Bridge) {
        self.nav.connect(bridge);
    }

    /// 重新取提醒并按筛选条件摆进表里。
    fn reload(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        match self.service.reminders() {
            Ok(reminders) => {
                self.load_error = None;
                self.loaded = reminders;
            }
            Err(error) => self.load_error = Some(error.to_string()),
        }
        // "事项"下拉：全部，加上这次取到的各种事项（保持先后，去重）
        let mut kinds: Vec<String> = vec![ALL_OPTION.to_string()];
        for reminder in &self.loaded {
            if !kinds.contains(&reminder.kind) {
                kinds.push(reminder.kind.clone());
            }
        }
        self.kind.update(cx, |select, cx| {
            select.set_items(kinds, window, cx);
            // 原来选的事项这次没有了：回到"全部"
            if select.selected_value().is_none() {
                select.set_selected_value(&ALL_OPTION.to_string(), window, cx);
            }
        });
        self.apply_filters(cx);
    }

    fn apply_filters(&mut self, cx: &mut Context<Self>) {
        let level = self
            .level
            .read(cx)
            .selected_value()
            .and_then(|name| level_of(name));
        let kind = self
            .kind
            .read(cx)
            .selected_value()
            .filter(|name| name.as_str() != ALL_OPTION)
            .cloned();
        self.shown = self
            .loaded
            .iter()
            .filter(|reminder| level.is_none_or(|wanted| reminder.level == wanted))
            .filter(|reminder| {
                kind.as_ref()
                    .is_none_or(|name| reminder.kind == name.as_str())
            })
            .cloned()
            .collect();
        let rows: Vec<Vec<GridCell>> = self
            .shown
            .iter()
            .map(|reminder| {
                let (tag_text, tag_kind) = level_tag(reminder.level);
                vec![
                    GridCell::Tag(tag_kind, tag_text.to_string()),
                    GridCell::text(reminder.kind.clone()),
                    GridCell::text(reminder.employee_name.clone()),
                    GridCell::text(reminder.department.clone()),
                    GridCell::text(reminder.subject.clone()),
                    GridCell::Number(dates::format_day(reminder.due_on)),
                    GridCell::Number(days_text(reminder.days_left)),
                    GridCell::Link("去处理".to_string()),
                ]
            })
            .collect();
        grid::show_rows(&self.table, rows, cx);
        cx.notify();
    }

    fn on_table_event(&mut self, event: &TableEvent, window: &mut Window, cx: &mut Context<Self>) {
        match event {
            // 点一行：跳到这个人的档案里对应的那一页
            TableEvent::SelectRow(row_ix) => {
                if let Some(reminder) = self.shown.get(*row_ix) {
                    let to = Go::Employee(reminder.employee, tab_for(&reminder.kind_code));
                    self.nav.go(to, window, cx);
                }
            }
            // 使用者拖完了列边界：记住新的宽度，之后窗口变宽变窄都按它来分配
            TableEvent::ColumnWidthsChanged(widths) => {
                table_fit::after_column_resize(&self.table, widths, cx);
            }
            _ => {}
        }
    }

    // --- 界面测试用的入口 -------------------------------------------------------

    /// 此刻显示在表里的提醒（界面测试用）。
    pub fn shown(&self) -> &[Reminder] {
        &self.shown
    }

    /// 按缓急筛选（界面测试用）；`None` 是不限。
    pub fn filter_level(
        &mut self,
        level: Option<ReminderLevel>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let name = level_name(level).to_string();
        self.level.update(cx, |select, cx| {
            select.set_selected_value(&name, window, cx)
        });
        self.apply_filters(cx);
    }

    /// 点表里第 `row_ix` 行（界面测试用）：应当跳到这个人的档案。
    pub fn open(&mut self, row_ix: usize, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(reminder) = self.shown.get(row_ix) {
            let to = Go::Employee(reminder.employee, tab_for(&reminder.kind_code));
            self.nav.go(to, window, cx);
        }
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
                "缓急",
                div()
                    .w(LEVEL_WIDTH)
                    .child(Select::new(&self.level).h(CONTROL_HEIGHT)),
                cx,
            ))
            .child(widgets::field(
                "事项",
                div()
                    .w(KIND_WIDTH)
                    .child(Select::new(&self.kind).h(CONTROL_HEIGHT)),
                cx,
            ))
            .into_any_element()
    }
}

impl Render for RemindersPage {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        let count = |level: ReminderLevel| {
            self.loaded
                .iter()
                .filter(|reminder| reminder.level == level)
                .count()
        };
        let subtitle = format!(
            "共 {} 条 · 已过期 {} · 紧急 {} · 即将到期 {}",
            self.loaded.len(),
            count(ReminderLevel::Expired),
            count(ReminderLevel::Urgent),
            count(ReminderLevel::Upcoming)
        );
        div()
            .v_flex()
            .size_full()
            .gap_4()
            .child(widgets::page_header(
                "到期提醒",
                "劳动合同、资格证到期和临近退休的事项，已过期的排最前。提前多少天提醒在「系统管理 › 系统参数」里设置。",
                cx,
            ))
            .child(
                widgets::card(cx)
                    .flex_1()
                    .min_h_0()
                    .child(widgets::card_header("提醒事项", Some(subtitle.into()), cx))
                    .child(self.render_filters(cx))
                    .when_some(self.load_error.clone(), |card, error| {
                        card.child(widgets::error_banner(&error, cx))
                    })
                    .when(self.shown.is_empty() && self.load_error.is_none(), |card| {
                        card.child(div().flex_1().child(widgets::nothing_here(
                            if self.loaded.is_empty() {
                                "目前没有需要提醒的事项。"
                            } else {
                                "没有符合筛选条件的提醒，换个条件试试。"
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
                            .flex_shrink_0()
                            .px_4()
                            .py_2()
                            .border_t_1()
                            .border_color(theme.border)
                            .text_xs()
                            .text_color(theme.muted_foreground)
                            .child("点一行（或行尾的「去处理」）打开这个人的档案；续签合同、更新证书都在那里登记。"),
                    ),
            )
    }
}
