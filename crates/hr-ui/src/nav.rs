//! 导航：一级五组和各自的页面。
//!
//! 一级导航固定为人员信息、工资、社保、报表、系统管理，定稿前不得自行增删。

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
    MyViews,
    Dictionary,
    SystemParams,
    DataImport,
    Backup,
    AuditLog,
}

impl Page {
    /// 所在一级模块的名称，也就是面包屑的第一级。
    pub fn group(self) -> &'static str {
        match self {
            Page::Employees
            | Page::Organization
            | Page::Contracts
            | Page::StatusChanges
            | Page::Reminders => "人员信息",
            Page::RosterActive
            | Page::RosterLeft
            | Page::RosterEarlyRetired
            | Page::RosterNotJoined
            | Page::MyViews => "报表",
            Page::Dictionary
            | Page::SystemParams
            | Page::DataImport
            | Page::Backup
            | Page::AuditLog => "系统管理",
        }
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
            Page::MyViews => "我的视图",
            Page::Dictionary => "数据字典",
            Page::SystemParams => "系统参数",
            Page::DataImport => "数据导入",
            Page::Backup => "备份与恢复",
            Page::AuditLog => "操作日志",
        }
    }

    /// 每个一级模块的首页：点面包屑的第一级回到这里。工资、社保还没有页面。
    pub fn home(group: &str) -> Option<Page> {
        match group {
            "人员信息" => Some(Page::Employees),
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
            Page::MyViews => "nav-my-views",
            Page::Dictionary => "nav-dictionary",
            Page::SystemParams => "nav-system-params",
            Page::DataImport => "nav-data-import",
            Page::Backup => "nav-backup",
            Page::AuditLog => "nav-audit-log",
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
            Page::MyViews => IconName::SlidersHorizontal,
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

/// 左侧菜单的全部分组，顺序即显示顺序。
pub const NAV_GROUPS: [NavGroup; 5] = [
    NavGroup {
        label: "人员信息",
        icon: IconName::Contact,
        tag: None,
        items: &[
            Page::Employees,
            Page::Organization,
            Page::Contracts,
            Page::StatusChanges,
            Page::Reminders,
        ],
    },
    NavGroup {
        label: "工资",
        icon: IconName::Wallet,
        tag: Some("第 2 期"),
        items: &[],
    },
    NavGroup {
        label: "社保",
        icon: IconName::ShieldCheck,
        tag: Some("第 2 期"),
        items: &[],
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

/// 一级模块名称对应的菜单序号；工资、社保还没有页面，但也占一个位置。
pub fn group_index(label: &str) -> Option<usize> {
    NAV_GROUPS.iter().position(|group| group.label == label)
}
