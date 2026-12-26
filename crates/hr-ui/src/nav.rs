//! 导航：一级六组和各自的页面。
//!
//! 一级导航为人员信息、组织与岗位、工资、社保、报表、系统管理。前五组是使用者 2026-12-18 定的；
//! 2026-12-20 终端用户评审提出"组织与岗位"要单独成一级（原来在"人员信息"下面），使用者 2026-12-21 接受。
//! 定稿前不得自行增删。

use gpui_kit::assets::IconName;

/// 左侧菜单能到达的每一个页面。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Page {
    Employees,
    Organization,
    Contracts,
    StatusChanges,
    Reminders,
    RosterActive,
    RosterLeft,
    RosterEarlyRetired,
    RosterNotJoined,
    /// 工资及社保报表（2026-12-26 登记，共用底座；页面内容归它自己的界面文件）。
    PayReport,
    /// 人员、工资、社保的分析图表（同上）。
    Charts,
    MyViews,
    Dictionary,
    SystemParams,
    DataImport,
    Backup,
    AuditLog,
    Payroll,
    SalaryStandards,
    TaxData,
    PayRules,
    /// 二期第 2 步"社保"组的三个页面（2026-12-26 登记；页面由工作包 S6～S8 施工）。
    SocialEnrollment,
    SocialBase,
    SocialParams,
}

impl Page {
    /// 所在一级模块的名称，也就是面包屑的第一级。
    pub fn group(self) -> &'static str {
        match self {
            Page::Employees | Page::Contracts | Page::StatusChanges | Page::Reminders => "人员信息",
            Page::Organization => "组织与岗位",
            Page::RosterActive
            | Page::RosterLeft
            | Page::RosterEarlyRetired
            | Page::RosterNotJoined
            | Page::PayReport
            | Page::Charts
            | Page::MyViews => "报表",
            Page::Payroll | Page::SalaryStandards | Page::TaxData | Page::PayRules => "工资",
            Page::SocialEnrollment | Page::SocialBase | Page::SocialParams => "社保",
            Page::Dictionary
            | Page::SystemParams
            | Page::DataImport
            | Page::Backup
            | Page::AuditLog => "系统管理",
        }
    }

    /// 这一项所在的一级模块是不是只有这一个页面、而且和它同名（组织与岗位）。
    /// 是的话左侧菜单里一级项直接就是这一页，面包屑也只有一级。
    pub fn is_whole_group(self) -> bool {
        self.title() == self.group()
    }

    /// 一级模块在左侧菜单里的序号。
    pub fn group_index(self) -> Option<usize> {
        group_index(self.group())
    }

    /// 页面名称，用在左侧菜单和面包屑上。
    pub fn title(self) -> &'static str {
        match self {
            Page::Employees => "员工档案",
            Page::Organization => "组织与岗位",
            Page::Contracts => "劳动合同",
            Page::StatusChanges => "状态变动",
            Page::Reminders => "到期提醒",
            Page::RosterActive => "在职人员名册",
            Page::RosterLeft => "离职人员花名册",
            Page::RosterEarlyRetired => "内退人员花名册",
            Page::RosterNotJoined => "未正式入职人员花名册",
            Page::PayReport => "工资及社保报表",
            Page::Charts => "分析图表",
            Page::MyViews => "我的视图",
            Page::Payroll => "工资表",
            Page::SalaryStandards => "薪酬标准",
            Page::TaxData => "个税资料",
            Page::PayRules => "工资规则",
            Page::Dictionary => "数据字典",
            Page::SystemParams => "系统参数",
            Page::DataImport => "数据导入",
            Page::Backup => "备份与恢复",
            Page::AuditLog => "操作日志",
            Page::SocialEnrollment => "参保信息",
            Page::SocialBase => "缴费基数",
            Page::SocialParams => "缴费参数",
        }
    }

    /// 每个一级模块的首页：点面包屑的第一级回到这里。工资的首页是工资表，社保的首页是参保信息。
    pub fn home(group: &str) -> Option<Page> {
        match group {
            "人员信息" => Some(Page::Employees),
            "组织与岗位" => Some(Page::Organization),
            "工资" => Some(Page::Payroll),
            "社保" => Some(Page::SocialEnrollment),
            "报表" => Some(Page::RosterActive),
            "系统管理" => Some(Page::Dictionary),
            _ => None,
        }
    }

    /// 菜单项的元素编号：组件库用它区分各项、保存键盘焦点。
    pub(crate) fn id(self) -> &'static str {
        match self {
            Page::Employees => "nav-employees",
            Page::Organization => "nav-organization",
            Page::Contracts => "nav-contracts",
            Page::StatusChanges => "nav-status-changes",
            Page::Reminders => "nav-reminders",
            Page::RosterActive => "nav-roster-active",
            Page::RosterLeft => "nav-roster-left",
            Page::RosterEarlyRetired => "nav-roster-early-retired",
            Page::RosterNotJoined => "nav-roster-not-joined",
            Page::PayReport => "nav-pay-report",
            Page::Charts => "nav-charts",
            Page::MyViews => "nav-my-views",
            Page::Payroll => "nav-payroll",
            Page::SalaryStandards => "nav-salary-standards",
            Page::TaxData => "nav-tax-data",
            Page::PayRules => "nav-pay-rules",
            Page::Dictionary => "nav-dictionary",
            Page::SystemParams => "nav-system-params",
            Page::DataImport => "nav-data-import",
            Page::Backup => "nav-backup",
            Page::AuditLog => "nav-audit-log",
            Page::SocialEnrollment => "nav-social-enrollment",
            Page::SocialBase => "nav-social-base",
            Page::SocialParams => "nav-social-params",
        }
    }

    /// 菜单项前的图标。
    pub(crate) fn icon(self) -> IconName {
        match self {
            Page::Employees => IconName::Users,
            Page::Organization => IconName::Network,
            Page::Contracts => IconName::FileText,
            Page::StatusChanges => IconName::ArrowLeftRight,
            Page::Reminders => IconName::Clock,
            Page::RosterActive
            | Page::RosterLeft
            | Page::RosterEarlyRetired
            | Page::RosterNotJoined => IconName::FileSpreadsheet,
            // 报表组和图表页要拉开：组用柱状图，工资报表用钱袋，分析图表用饼图（都在完整图标集里）
            Page::PayReport => IconName::Coins,
            Page::Charts => IconName::ChartPie,
            Page::MyViews => IconName::SlidersHorizontal,
            Page::Payroll => IconName::Table2,
            Page::SalaryStandards => IconName::HandCoins,
            Page::TaxData => IconName::ReceiptText,
            Page::PayRules => IconName::BadgePercent,
            Page::SocialEnrollment => IconName::IdCard,
            Page::SocialBase => IconName::Calculator,
            Page::SocialParams => IconName::Landmark,
            Page::Dictionary => IconName::BookOpen,
            Page::SystemParams => IconName::Settings,
            Page::DataImport => IconName::Upload,
            Page::Backup => IconName::Database,
            Page::AuditLog => IconName::ScrollText,
        }
    }
}

/// 左侧菜单里的一组，也就是一级菜单。
pub struct NavGroup {
    pub label: &'static str,
    /// 组名前面的图标。
    pub icon: IconName,
    /// 组名后面的标注，如"第 2 期"。
    pub tag: Option<&'static str>,
    /// 组里的页面，也就是二级菜单；点组名展开或收起。
    pub items: &'static [Page],
}

impl NavGroup {
    /// 这一组是不是只有一个页面、而且和组同名：这时一级项直接就是这一页，不再套一层二级菜单。
    pub fn is_leaf(&self) -> bool {
        let [page] = self.items else {
            return false;
        };
        page.title() == self.label
    }
}

/// 左侧菜单的全部分组，顺序即显示顺序。
pub const NAV_GROUPS: [NavGroup; 6] = [
    NavGroup {
        label: "人员信息",
        icon: IconName::Contact,
        tag: None,
        items: &[
            Page::Employees,
            Page::Contracts,
            Page::StatusChanges,
            Page::Reminders,
        ],
    },
    NavGroup {
        label: "组织与岗位",
        icon: IconName::Network,
        tag: None,
        items: &[Page::Organization],
    },
    NavGroup {
        label: "工资",
        icon: IconName::Wallet,
        tag: None,
        items: &[
            Page::Payroll,
            Page::SalaryStandards,
            Page::TaxData,
            Page::PayRules,
        ],
    },
    NavGroup {
        label: "社保",
        icon: IconName::ShieldCheck,
        tag: None,
        items: &[Page::SocialEnrollment, Page::SocialBase, Page::SocialParams],
    },
    NavGroup {
        label: "报表",
        icon: IconName::ChartColumn,
        tag: None,
        items: &[
            Page::RosterActive,
            Page::RosterLeft,
            Page::RosterEarlyRetired,
            Page::RosterNotJoined,
            Page::PayReport,
            Page::Charts,
            Page::MyViews,
        ],
    },
    NavGroup {
        label: "系统管理",
        icon: IconName::Settings2,
        tag: None,
        items: &[
            Page::Dictionary,
            Page::SystemParams,
            Page::DataImport,
            Page::Backup,
            Page::AuditLog,
        ],
    },
];

/// 一级模块名称对应的菜单序号。
pub fn group_index(label: &str) -> Option<usize> {
    NAV_GROUPS.iter().position(|group| group.label == label)
}
