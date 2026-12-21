//! 劳动合同页：每个人的现行合同和到期情况，已到期的排最前，其次是快到期的。
//!
//! 这里只查看和筛选；新增、修改、作废合同在员工档案的"合同"页签里做（点一行就过去）。
//! 筛选条件不变的时候默认只列算作在职的人。

use std::sync::Arc;

use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::select::{Select, SelectEvent, SelectState};
use gpui_kit::component::table::{TableEvent, TableState};
use gpui_kit::component::{ActiveTheme, IndexPath, StyledExt};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, AppContext, Context, Entity, IntoElement, ParentElement, Render, Styled, Window,
    div, px,
};

use hr_app::{ContractRow, HrService};
use hr_domain::contract::ReminderLevel;
use hr_domain::model::codes;

use crate::grid::{self, GridCell, GridColumn, GridTable, TagKind};
use crate::metrics::CONTROL_HEIGHT;
use crate::pages::DetailTab;
use crate::support::{Bridge, DataHub, Go, Navigator};
use crate::table_fit;
use crate::widgets;

const STATE_WIDTH: gpui_kit::Pixels = px(170.);

const COLUMNS: [GridColumn; 9] = [
    GridColumn::new("employee_no", "工号", 92.),
    GridColumn::new("name", "姓名", 84.),
    GridColumn::new("department", "部门", 110.),
    GridColumn::new("post", "职务", 100.),
    GridColumn::new("status", "状态", 72.),
    GridColumn::new("contract", "合同", 150.),
    GridColumn::new("period", "起止日期", 190.),
    GridColumn::new("expiry", "到期情况", 130.),
    GridColumn::right("total", "份数", 56.),
];

/// 一份合同在筛选时的归类。界面测试按它指定筛选条件。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ContractState {
    Expired,
    Urgent,
    Upcoming,
    /// 固定期限，还不在提醒期内。
    Quiet,
    OpenEnded,
    EndUnknown,
    NotRecorded,
}

impl ContractState {
    fn name(self) -> &'static str {
        match self {
            ContractState::Expired => "已到期",
            ContractState::Urgent => "紧急",
            ContractState::Upcoming => "即将到期",
            ContractState::Quiet => "不在提醒期内",
            ContractState::OpenEnded => "无固定期限",
            ContractState::EndUnknown => "结束日期未登记",
            ContractState::NotRecorded => "未登记",
        }
    }

    fn named(name: &str) -> Option<Self> {
        [
            ContractState::Expired,
            ContractState::Urgent,
            ContractState::Upcoming,
            ContractState::Quiet,
            ContractState::OpenEnded,
            ContractState::EndUnknown,
            ContractState::NotRecorded,
        ]
        .into_iter()
        .find(|state| state.name() == name)
    }
}

/// 缓急的标签颜色：红 = 已过期，橙 = 紧急，蓝 = 即将到期。
fn tag_kind(level: ReminderLevel) -> TagKind {
    match level {
        ReminderLevel::Expired => TagKind::Danger,
        ReminderLevel::Urgent => TagKind::Warning,
        ReminderLevel::Upcoming => TagKind::Info,
    }
}

fn state_of(row: &ContractRow) -> ContractState {
    match row.reminder {
        Some(ReminderLevel::Expired) => ContractState::Expired,
        Some(ReminderLevel::Urgent) => ContractState::Urgent,
        Some(ReminderLevel::Upcoming) => ContractState::Upcoming,
        None => match &row.current {
            None => ContractState::NotRecorded,
            Some(current) => match (&current.end_on, current.contract_type_code.as_str()) {
                (Some(_), _) => ContractState::Quiet,
                (None, code) if code == codes::contract_type::OPEN_ENDED => {
                    ContractState::OpenEnded
                }
                (None, _) => ContractState::EndUnknown,
            },
        },
    }
}

/// 劳动合同页。
pub struct ContractsPage {
    service: Arc<HrService>,
    nav: Navigator,
    /// 全部行，服务层已经按缓急排好。
    loaded: Vec<ContractRow>,
    /// 筛选后显示在表里的那些，下标与表里的行一致。
    shown: Vec<ContractRow>,
    load_error: Option<String>,
    /// 到期情况筛选；"全部"是不限。
    state: Entity<SelectState<Vec<String>>>,
    /// 是否连不算在职的人（已离职、退休、内退、未正式入职）一起列出来。
    include_inactive: bool,
    table: Entity<TableState<GridTable>>,
}

impl ContractsPage {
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
        let states: Vec<String> = std::iter::once("全部".to_string())
            .chain(
                [
                    ContractState::Expired,
                    ContractState::Urgent,
                    ContractState::Upcoming,
                    ContractState::Quiet,
                    ContractState::OpenEnded,
                    ContractState::EndUnknown,
                    ContractState::NotRecorded,
                ]
                .into_iter()
                .map(ContractState::name)
                .map(str::to_string),
            )
            .collect();
        let state = cx.new(|cx| SelectState::new(states, Some(IndexPath::new(0)), window, cx));
        cx.subscribe_in(
            &state,
            window,
            |this, _, _: &SelectEvent<Vec<String>>, _, cx| {
                this.apply_filters(cx);
            },
        )
        .detach();
        // 在员工档案里登记、修改、作废了合同，这里跟着变
        cx.observe_in(hub, window, |this, _, window, cx| this.reload(window, cx))
            .detach();

        let mut page = Self {
            service,
            nav: Navigator::default(),
            loaded: Vec::new(),
            shown: Vec::new(),
            load_error: None,
            state,
            include_inactive: false,
            table,
        };
        page.reload(window, cx);
        page
    }

    /// 外壳建好之后登记跳转通道。
    pub fn connect_shell(&mut self, bridge: Bridge) {
        self.nav.connect(bridge);
    }

    /// 重新取数并按筛选条件摆进表里。
    fn reload(&mut self, _: &mut Window, cx: &mut Context<Self>) {
        match self.service.contract_rows() {
            Ok(rows) => {
                self.load_error = None;
                self.loaded = rows;
            }
            // 取不到时保留上一次的内容，在卡片里说明原因
            Err(error) => self.load_error = Some(error.to_string()),
        }
        self.apply_filters(cx);
    }

    fn apply_filters(&mut self, cx: &mut Context<Self>) {
        let wanted = self
            .state
            .read(cx)
            .selected_value()
            .and_then(|name| ContractState::named(name));
        self.shown = self
            .loaded
            .iter()
            .filter(|row| self.include_inactive || row.active)
            .filter(|row| wanted.is_none_or(|wanted| state_of(row) == wanted))
            .cloned()
            .collect();
        let rows: Vec<Vec<GridCell>> = self
            .shown
            .iter()
            .map(|row| {
                let current = row.current.as_ref();
                let contract = current
                    .map(|current| format!("{} · {}", current.contract_type, current.sequence))
                    .unwrap_or_default();
                let period = current
                    .map(|current| {
                        current.end_on.clone().map_or_else(
                            || format!("{} 起", current.start_on),
                            |end| format!("{} 至 {end}", current.start_on),
                        )
                    })
                    .unwrap_or_default();
                // 有缓急的一定有现行合同；没有合同的只能是没有提醒
                let expiry = match (row.reminder, current) {
                    (Some(level), Some(current)) => {
                        GridCell::Tag(tag_kind(level), current.expiry_text.clone())
                    }
                    (_, Some(current)) => GridCell::text(current.expiry_text.clone()),
                    (_, None) => GridCell::Empty,
                };
                vec![
                    GridCell::Mono(row.employee_no.clone()),
                    GridCell::text(row.name.clone()),
                    GridCell::text(row.department.clone()),
                    GridCell::text(row.post.clone()),
                    // 不算在职的人（勾选后才列出）的状态用次要色，和在职的区分开
                    if row.active {
                        GridCell::text(row.status.clone())
                    } else {
                        GridCell::Muted(row.status.clone())
                    },
                    GridCell::text(contract),
                    GridCell::text(period),
                    expiry,
                    GridCell::number(row.total),
                ]
            })
            .collect();
        grid::show_rows(&self.table, rows, cx);
        cx.notify();
    }

    fn on_table_event(&mut self, event: &TableEvent, window: &mut Window, cx: &mut Context<Self>) {
        match event {
            // 点一行：到这个人的档案，停在"合同"页签
            TableEvent::SelectRow(row_ix) => {
                if let Some(row) = self.shown.get(*row_ix) {
                    self.nav
                        .go(Go::Employee(row.id, DetailTab::Contracts), window, cx);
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

    /// 此刻显示在表里的人（界面测试用）。
    pub fn shown(&self) -> &[ContractRow] {
        &self.shown
    }

    /// 按到期情况筛选；`None` 是不限（界面测试用）。
    pub fn filter_state(
        &mut self,
        state: Option<ContractState>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let name = state.map_or("全部", ContractState::name).to_string();
        self.state.update(cx, |select, cx| {
            select.set_selected_value(&name, window, cx)
        });
        self.apply_filters(cx);
    }

    /// 是否连不算在职的人一起列（界面测试用）。
    pub fn include_inactive(&mut self, include: bool, cx: &mut Context<Self>) {
        self.include_inactive = include;
        self.apply_filters(cx);
    }

    /// 点表里第 `row_ix` 行（界面测试用）：应当跳到这个人的档案。
    pub fn open(&mut self, row_ix: usize, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(row) = self.shown.get(row_ix) {
            self.nav
                .go(Go::Employee(row.id, DetailTab::Contracts), window, cx);
        }
    }

    fn render_filters(&self, cx: &mut Context<Self>) -> AnyElement {
        div()
            .h_flex()
            .items_end()
            .gap_4()
            .px_4()
            .pb_3()
            .flex_shrink_0()
            .child(widgets::field(
                "到期情况",
                div()
                    .w(STATE_WIDTH)
                    .child(Select::new(&self.state).h(CONTROL_HEIGHT)),
                cx,
            ))
            .child(
                Checkbox::new("contracts-include-inactive")
                    .label("包含已离职、退休、内退、未正式入职的人员")
                    .checked(self.include_inactive)
                    .on_click(cx.listener(|this, checked: &bool, _, cx| {
                        this.include_inactive = *checked;
                        this.apply_filters(cx);
                    })),
            )
            .into_any_element()
    }
}

impl Render for ContractsPage {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        let count = |state: ContractState| {
            self.loaded
                .iter()
                .filter(|row| row.active || self.include_inactive)
                .filter(|row| state_of(row) == state)
                .count()
        };
        let subtitle = format!(
            "共 {} 人 · 已到期 {} · 紧急 {} · 即将到期 {} · 未登记 {}",
            self.loaded
                .iter()
                .filter(|row| row.active || self.include_inactive)
                .count(),
            count(ContractState::Expired),
            count(ContractState::Urgent),
            count(ContractState::Upcoming),
            count(ContractState::NotRecorded),
        );
        div()
            .v_flex()
            .size_full()
            .gap_4()
            .child(widgets::page_header(
                "劳动合同",
                "每个人的现行合同和到期情况。点一行打开这个人的档案，在「合同」页签里新增、修改或作废合同。",
                cx,
            ))
            .child(
                widgets::card(cx)
                    .flex_1()
                    .min_h_0()
                    .child(widgets::card_header("合同清单", Some(subtitle.into()), cx))
                    .child(self.render_filters(cx))
                    .when_some(self.load_error.clone(), |card, error| {
                        card.child(widgets::error_banner(&error, cx))
                    })
                    .when(self.shown.is_empty() && self.load_error.is_none(), |card| {
                        card.child(div().flex_1().child(widgets::nothing_here(
                            "没有符合筛选条件的合同，换个条件试试。",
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
                            .child("到期情况和缓急按今天的日期计算；提前多少天提醒在「系统管理 › 系统参数」里设置。"),
                    ),
            )
    }
}
