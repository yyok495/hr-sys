//! 员工详情"工资社保"页签：这个人某一年度（年度可切换）的工资、社保逐月明细
//! （2026-12-26 登记的空壳；逐月明细的表格和月份点选归这个文件）。
//!
//! 数据来自 `HrService::employee_pay_year`（一条条 [`MonthFacts`]，和"工资及社保报表"
//! 共用同一套事实），界面只摆出来，不做计算。做成 GPUI 实体是因为它要自己响应
//! "换年度""点选某个月"：状态在 [`PayYearPane`] 上，员工档案页只在换人的时候通知它。

use gpui_kit::component::ActiveTheme as _;
use gpui_kit::component::StyledExt as _;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, App, Context, InteractiveElement, IntoElement, ParentElement, Pixels, Styled,
    TestSupportExt, div, px,
};

use hr_app::{EmployeeId, HrService};
use hr_domain::dates::YearMonth;
use hr_domain::report::MonthFacts;

use crate::widgets;

/// "工资社保"页签的内容实体。
pub struct PayYearPane {
    /// 现在显示的是谁；还没选中人时是 `None`（页面只在选中变化时调 [`Self::show`]）。
    employee: Option<EmployeeId>,
    /// 现在的年度；没有工资数据、还没选过时是 `None`。
    year: Option<i32>,
    /// 年度切换的备选：全库有工资数据的年份，新的在前。
    years: Vec<i32>,
    /// 这个人这一年的逐月事实。
    facts: Vec<MonthFacts>,
    /// 点选中的月份（界面实现时要靠它带出当月明细）。
    selected_month: Option<YearMonth>,
    /// 取数失败的原因（直接可显示）；没有问题时是 `None`。
    problem: Option<String>,
}

impl PayYearPane {
    pub fn new(_cx: &mut Context<Self>) -> Self {
        Self {
            employee: None,
            year: None,
            years: Vec::new(),
            facts: Vec::new(),
            selected_month: None,
            problem: None,
        }
    }

    /// 选中的人变了：换了人才重新取数，年度默认取最新的（页面在换人时调用）。
    /// 同一个人重复调用不重新取数——年度没换，数据就还是那份。
    pub fn show(&mut self, service: &HrService, employee: EmployeeId, cx: &mut Context<Self>) {
        if self.employee == Some(employee) {
            return;
        }
        self.employee = Some(employee);
        self.problem = None;
        // 备选年度取全库的（这个人某年没有记录时也能切到别的年份去看）；
        // 第一次看这个人时默认停在最新的一年
        self.years = service.pay_report_years();
        match self.year.or_else(|| self.years.first().copied()) {
            Some(year) => self.set_year(year, service, cx),
            None => {
                // 库里一个工资月份都没有：不是错，界面显示"没有记录"
                self.year = None;
                self.facts = Vec::new();
                self.selected_month = None;
            }
        }
        cx.notify();
    }

    /// 换一个年度并重新取数（界面上的年度切换）。
    pub fn set_year(&mut self, year: i32, service: &HrService, cx: &mut Context<Self>) {
        self.year = Some(year);
        self.selected_month = None;
        self.problem = None;
        let Some(employee) = self.employee else {
            return;
        };
        match service.employee_pay_year(employee, year) {
            Ok(facts) => self.facts = facts,
            Err(error) => {
                // 取不到就不显示旧数据，原因原样给出
                self.facts = Vec::new();
                self.problem = Some(error.to_string());
            }
        }
        cx.notify();
    }

    // --- 现状（界面测试要读的） ---

    /// 现在显示的是谁。
    pub fn employee(&self) -> Option<EmployeeId> {
        self.employee
    }

    /// 现在的年度。
    pub fn year(&self) -> Option<i32> {
        self.year
    }

    /// 这个人这一年的逐月事实。
    pub fn facts(&self) -> &[MonthFacts] {
        &self.facts
    }

    /// 点选中的月份。
    pub fn selected_month(&self) -> Option<YearMonth> {
        self.selected_month
    }

    /// 详情分栏里的内容。`width` 是详情分栏现在的宽度（默认 360px、可拖宽），
    /// 排版按它来，别按整窗宽度。
    pub fn render_pane(&self, _width: Pixels, cx: &App) -> AnyElement {
        div()
            .id("pay-year-pane")
            .test_support()
            .v_flex()
            .gap_2()
            .child(widgets::section_title("工资与社保（按年度）", cx))
            // 闭包参数标成 String（不标会被推断成 &str，编译不过——AGENTS.md 第 10 节的老坑）
            .when_some(self.problem.clone(), |pane, problem: String| {
                pane.child(widgets::error_banner(&problem, cx))
            })
            .child(
                div()
                    .text_sm()
                    .text_color(cx.theme().muted_foreground)
                    .line_height(px(20.))
                    .child("正在建设中：这一年的工资、社保逐月明细随后提供"),
            )
            .into_any_element()
    }
}
