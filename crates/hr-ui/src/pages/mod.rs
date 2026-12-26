//! 各页面。每个页面是一个独立的视图实体，由外壳按当前导航决定显示哪一个。
//!
//! 页面之间不互相引用：要跳到别的页面时告诉外壳（[`crate::AppShell::show_employee`]），
//! 数据变了则碰一下共用的登记处（[`DataHub`]），其余页面各自重新取数。

pub mod audit_log;
pub mod backup;
pub mod charts;
pub mod contracts;
pub mod data_import;
pub mod dictionary;
pub mod employees;
pub mod my_views;
pub mod organization;
pub mod parameters;
pub mod pay;
pub mod pay_report;
pub mod reminders;
pub mod roster;
pub mod social_base;
pub mod social_enrollment;
pub mod social_params;
pub mod status_change;

use std::sync::Arc;

use gpui_kit::{AnyElement, App, AppContext, Entity, IntoElement, Window};

use hr_app::{HrService, RosterKind};

use crate::nav::Page;
use crate::support::{Bridge, DataHub};

pub use employees::DetailTab;

/// 全部页面实体。程序启动时一次建好，切页面只是换着显示。
pub struct Pages {
    pub employees: Entity<employees::EmployeesPage>,
    pub dictionary: Entity<dictionary::DictionaryPage>,
    pub organization: Entity<organization::OrganizationPage>,
    pub parameters: Entity<parameters::ParametersPage>,
    pub audit_log: Entity<audit_log::AuditLogPage>,
    pub backup: Entity<backup::BackupPage>,
    pub contracts: Entity<contracts::ContractsPage>,
    pub data_import: Entity<data_import::DataImportPage>,
    pub status_change: Entity<status_change::StatusChangePage>,
    pub reminders: Entity<reminders::RemindersPage>,
    /// 四张名册页，下标同 [`RosterKind::ALL`]。
    pub rosters: [Entity<roster::RosterPage>; 4],
    pub my_views: Entity<my_views::MyViewsPage>,
    pub payroll: Entity<pay::payroll::PayrollPage>,
    pub salary_standards: Entity<pay::standards::SalaryStandardsPage>,
    pub tax_data: Entity<pay::tax_data::TaxDataPage>,
    pub pay_rules: Entity<pay::rules::PayRulesPage>,
    /// 二期第 2 步"社保"组的三个页面（2026-12-26 登记；页面由工作包 S6～S8 施工）。
    pub social_enrollment: Entity<social_enrollment::SocialEnrollmentPage>,
    pub social_base: Entity<social_base::SocialBasePage>,
    pub social_params: Entity<social_params::SocialParamsPage>,
    /// "报表"组新登记的两页（2026-12-26，共用底座；页面内容归各自的界面文件）。
    pub pay_report: Entity<pay_report::PayReportPage>,
    pub charts: Entity<charts::ChartsPage>,
}

impl Pages {
    pub fn new(
        service: Arc<HrService>,
        hub: &Entity<DataHub>,
        window: &mut Window,
        cx: &mut App,
    ) -> Self {
        let rosters = RosterKind::ALL.map(|kind| {
            cx.new(|cx| roster::RosterPage::new(kind, Arc::clone(&service), hub, window, cx))
        });
        Self {
            employees: cx
                .new(|cx| employees::EmployeesPage::new(Arc::clone(&service), hub, window, cx)),
            dictionary: cx
                .new(|cx| dictionary::DictionaryPage::new(Arc::clone(&service), hub, window, cx)),
            organization: cx.new(|cx| {
                organization::OrganizationPage::new(Arc::clone(&service), hub, window, cx)
            }),
            parameters: cx
                .new(|cx| parameters::ParametersPage::new(Arc::clone(&service), hub, window, cx)),
            audit_log: cx
                .new(|cx| audit_log::AuditLogPage::new(Arc::clone(&service), hub, window, cx)),
            backup: cx.new(|cx| backup::BackupPage::new(Arc::clone(&service), hub, window, cx)),
            contracts: cx
                .new(|cx| contracts::ContractsPage::new(Arc::clone(&service), hub, window, cx)),
            status_change: cx.new(|cx| {
                status_change::StatusChangePage::new(Arc::clone(&service), hub, window, cx)
            }),
            data_import: cx
                .new(|cx| data_import::DataImportPage::new(Arc::clone(&service), hub, window, cx)),
            reminders: cx
                .new(|cx| reminders::RemindersPage::new(Arc::clone(&service), hub, window, cx)),
            rosters,
            my_views: cx
                .new(|cx| my_views::MyViewsPage::new(Arc::clone(&service), hub, window, cx)),
            payroll: cx
                .new(|cx| pay::payroll::PayrollPage::new(Arc::clone(&service), hub, window, cx)),
            salary_standards: cx.new(|cx| {
                pay::standards::SalaryStandardsPage::new(Arc::clone(&service), hub, window, cx)
            }),
            tax_data: cx
                .new(|cx| pay::tax_data::TaxDataPage::new(Arc::clone(&service), hub, window, cx)),
            pay_rules: cx
                .new(|cx| pay::rules::PayRulesPage::new(Arc::clone(&service), hub, window, cx)),
            social_enrollment: cx.new(|cx| {
                social_enrollment::SocialEnrollmentPage::new(Arc::clone(&service), hub, window, cx)
            }),
            social_base: cx
                .new(|cx| social_base::SocialBasePage::new(Arc::clone(&service), hub, window, cx)),
            social_params: cx.new(|cx| {
                social_params::SocialParamsPage::new(Arc::clone(&service), hub, window, cx)
            }),
            pay_report: cx
                .new(|cx| pay_report::PayReportPage::new(Arc::clone(&service), hub, window, cx)),
            charts: cx.new(|cx| charts::ChartsPage::new(Arc::clone(&service), hub, window, cx)),
        }
    }

    /// 某张名册的页面。
    pub fn roster(&self, kind: RosterKind) -> &Entity<roster::RosterPage> {
        &self.rosters[RosterKind::ALL
            .iter()
            .position(|found| *found == kind)
            .expect("名册类型都在 ALL 里")]
    }

    /// 外壳建好之后登记跳转通道：页面里"去状态变动""查看这个人"这类按钮经过它回到外壳。
    pub fn connect_shell(&self, bridge: Bridge, cx: &mut App) {
        self.employees
            .update(cx, |page, _| page.connect_shell(bridge.clone()));
        self.contracts
            .update(cx, |page, _| page.connect_shell(bridge.clone()));
        self.data_import
            .update(cx, |page, _| page.connect_shell(bridge.clone()));
        self.status_change
            .update(cx, |page, _| page.connect_shell(bridge.clone()));
        self.reminders
            .update(cx, |page, _| page.connect_shell(bridge.clone()));
        self.my_views
            .update(cx, |page, _| page.connect_shell(bridge.clone()));
        for page in &self.rosters {
            page.update(cx, |page, _| page.connect_shell(bridge.clone()));
        }
        // 二期"工资"组的四个页面：跳转通道也在这里一次性分发——
        // 外壳只在启动时调一回本方法，后面的界面包只填各自页面文件、改不到这里
        self.payroll
            .update(cx, |page, _| page.connect_shell(bridge.clone()));
        self.salary_standards
            .update(cx, |page, _| page.connect_shell(bridge.clone()));
        self.tax_data
            .update(cx, |page, _| page.connect_shell(bridge.clone()));
        self.pay_rules
            .update(cx, |page, _| page.connect_shell(bridge.clone()));
        // 二期第 2 步"社保"组的三个页面同理
        self.social_enrollment
            .update(cx, |page, _| page.connect_shell(bridge.clone()));
        self.social_base
            .update(cx, |page, _| page.connect_shell(bridge.clone()));
        self.social_params
            .update(cx, |page, _| page.connect_shell(bridge.clone()));
        // "报表"组新登记的两页同理（跳转通道在启动时一次性分发）
        self.pay_report
            .update(cx, |page, _| page.connect_shell(bridge.clone()));
        self.charts
            .update(cx, |page, _| page.connect_shell(bridge.clone()));
    }

    /// 切到某个页面之前调用：让一到就要是最新数据的页面重新取数。
    pub fn refresh(&self, page: Page, cx: &mut App) {
        // 日志在别的页面操作之后才有新内容，每次切进来都重取
        if page == Page::AuditLog {
            self.audit_log.update(cx, |page, cx| page.reload(cx));
        }
    }

    /// 某个页面此刻该显示的内容。
    pub fn view(&self, page: Page, _cx: &App) -> AnyElement {
        match page {
            Page::Employees => self.employees.clone().into_any_element(),
            Page::Organization => self.organization.clone().into_any_element(),
            Page::Dictionary => self.dictionary.clone().into_any_element(),
            Page::SystemParams => self.parameters.clone().into_any_element(),
            Page::Backup => self.backup.clone().into_any_element(),
            Page::AuditLog => self.audit_log.clone().into_any_element(),
            Page::Contracts => self.contracts.clone().into_any_element(),
            Page::DataImport => self.data_import.clone().into_any_element(),
            Page::StatusChanges => self.status_change.clone().into_any_element(),
            Page::Reminders => self.reminders.clone().into_any_element(),
            Page::MyViews => self.my_views.clone().into_any_element(),
            Page::RosterActive => self.roster(RosterKind::Active).clone().into_any_element(),
            Page::RosterLeft => self.roster(RosterKind::Left).clone().into_any_element(),
            Page::RosterEarlyRetired => self
                .roster(RosterKind::EarlyRetired)
                .clone()
                .into_any_element(),
            Page::RosterNotJoined => self
                .roster(RosterKind::NotJoined)
                .clone()
                .into_any_element(),
            Page::Payroll => self.payroll.clone().into_any_element(),
            Page::SalaryStandards => self.salary_standards.clone().into_any_element(),
            Page::TaxData => self.tax_data.clone().into_any_element(),
            Page::PayRules => self.pay_rules.clone().into_any_element(),
            Page::SocialEnrollment => self.social_enrollment.clone().into_any_element(),
            Page::SocialBase => self.social_base.clone().into_any_element(),
            Page::SocialParams => self.social_params.clone().into_any_element(),
            Page::PayReport => self.pay_report.clone().into_any_element(),
            Page::Charts => self.charts.clone().into_any_element(),
        }
    }
}
