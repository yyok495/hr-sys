//! 应用外壳：标题栏 + 左侧菜单 + 面包屑栏 + 内容区 + 状态栏。
//!
//! 规范约定不用标签页，页面切换靠左侧菜单和面包屑；已打开的页面实体一直保留，切回去时状态还在。
//! 左侧菜单是两级树：一级（模块）可折叠，二级是页面。
//!
//! 所有页面共用一个服务层和一个数据变更登记处（[`DataHub`]）：哪个页面改了数据，
//! 其余页面自动重新取数，页面之间不互相引用。
//!
//! 标题栏的外观与配色控件在 [`appearance`]，退出前的备份询问在 [`exit`]。

mod appearance;
mod exit;

use std::rc::Rc;
use std::sync::Arc;

use gpui_kit::assets::IconName;
use gpui_kit::component::alert::Alert;
use gpui_kit::component::breadcrumb::{Breadcrumb, BreadcrumbItem};
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::{InputEvent, InputState};
use gpui_kit::component::kbd::Kbd;
use gpui_kit::component::notification::Notification;
use gpui_kit::component::sidebar::{Sidebar, SidebarMenu, SidebarMenuItem, SidebarToggleButton};
use gpui_kit::component::status_bar::StatusBar;
use gpui_kit::component::tag::Tag;
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::component::{ActiveTheme, Icon, Sizable, StyledExt, Theme, TitleBar, WindowExt};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, App, AppContext, Context, Entity, FocusHandle, Focusable, FontWeight, Hsla,
    InteractiveElement, IntoElement, KeyBinding, ParentElement, Render, SharedString,
    StatefulInteractiveElement, StyleRefinement, Styled, TestSupportExt, Window, div, px,
};

use hr_app::{EmployeeId, HrService};

use crate::backups;
use crate::metrics::{self, standard_input};
use crate::nav::{NAV_GROUPS, NavGroup, Page};
use crate::pages::{DetailTab, Pages};
use crate::support::{self, DataHub, Go};
use crate::theme;

/// 应用名称（标题栏、侧栏品牌区）。
const APP_NAME: &str = "HR_SYS";
/// 标题栏和侧栏品牌区里跟在应用名后面的说明。
const APP_TAGLINE: &str = "人事管理系统";
/// 程序版本（状态栏）：取自程序的版本号，升版本只改工作区 `Cargo.toml` 里的 `[workspace.package]`。
const APP_VERSION: &str = concat!("v", env!("CARGO_PKG_VERSION"));
/// 全局搜索框的元素编号。
const SEARCH_ID: &str = "global-search";
/// 到期提醒按钮的元素编号。
const REMINDERS_ID: &str = "open-reminders";
/// 状态栏里数据文件位置那一格的元素编号。
const STATUS_PATH_ID: &str = "status-data-path";
/// 内容区的元素编号。
const PAGE_HOST_ID: &str = "page-host";
/// 应用外壳的按键上下文：快捷键只在这个上下文里生效。
const KEY_CONTEXT: &str = "HrShell";

// 把输入焦点交给全局搜索框的动作。
gpui_kit::actions!(hr_ui, [FocusGlobalSearch]);

/// 注册快捷键。和界面初始化放在一起，程序入口和无头界面测试都会调用。
pub(crate) fn init(cx: &mut App) {
    cx.bind_keys([KeyBinding::new(
        "ctrl-k",
        FocusGlobalSearch,
        Some(KEY_CONTEXT),
    )]);
}

/// 主窗口里的全部界面状态。
pub struct AppShell {
    service: Arc<HrService>,
    hub: Entity<DataHub>,
    page: Page,
    sidebar_collapsed: bool,
    /// 每个一级菜单的"代数"。跨组跳转页面时给目标组加一，见 `render_group` 里的说明。
    group_generation: [u32; NAV_GROUPS.len()],
    /// 外壳自身的焦点句柄：窗口刚打开、没有任何控件获得焦点时由它持有焦点，
    /// 这样 Ctrl K 才有派发路径。
    focus_handle: FocusHandle,
    /// 全局搜索框：输入姓名或工号后回车，跳到员工档案并按关键字筛选。
    search: Entity<InputState>,
    pages: Pages,
    /// 状态栏和提醒按钮上的数字：总人数、算作在职的人数、到期提醒的条数。
    counts: Counts,
    /// 启动时应该让使用者知道的事（数据换到了备用位置、做了备份……），窗口画出来之后弹出。
    startup_notes: Vec<String>,
    /// 首页的到期提醒横幅被关掉时的提醒条数。条数和它一样就不再出现；处理完事情条数变了会重新出现。
    reminder_banner_dismissed_at: Option<usize>,
    /// 最近一份备份离现在多久（"今天 09:05""3 天前（……）"）；还没做过备份时是 `None`。
    /// 退出时的询问和状态栏用它。别的页面做了备份之后跟着更新。
    last_backup: Option<String>,
    /// 退出的询问（备份并退出 / 直接退出 / 取消）正开着。
    exit_prompt: bool,
    /// 退出时的备份正在后台做。
    exiting: bool,
}

/// 状态栏和提醒按钮上的数字。
#[derive(Debug, Clone, Copy, Default)]
struct Counts {
    total: usize,
    on_duty: usize,
    reminders: usize,
    /// 上一次取数有没有失败：失败时状态栏如实说明，不显示旧的数字。
    failed: bool,
}

impl AppShell {
    /// `startup_notes` 是启动后要告诉使用者的事，窗口画出来之后逐条弹出通知。
    pub fn new(
        service: Arc<HrService>,
        startup_notes: Vec<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let focus_handle = cx.focus_handle();
        focus_handle.focus(window, cx);
        let hub = cx.new(|_| DataHub::default());
        let search = cx.new(|cx| InputState::new(window, cx).placeholder("搜索姓名或工号"));
        let pages = Pages::new(Arc::clone(&service), &hub, window, cx);
        // 页面里的跳转（去状态变动、查看这个人）交给外壳来做；外壳自己还没建完，所以拿弱引用
        let shell = cx.weak_entity();
        pages.connect_shell(
            Rc::new(move |to, window, cx| {
                let _ = shell.update(cx, |shell, cx| shell.go(to, window, cx));
            }),
            cx,
        );

        cx.subscribe_in(
            &search,
            window,
            |this, _, event: &InputEvent, window, cx| {
                this.on_search_event(event, window, cx);
            },
        )
        .detach();
        // 任何页面改了数据，状态栏的数字、提醒按钮上的条数和"上次备份"跟着更新
        cx.observe(&hub, |this, _, cx| this.refresh_counts(cx))
            .detach();
        // 上次选的配色（青绿 / 蓝色）和外观（浅色、深色、跟随系统）存在界面设置里，启动时按它们来；
        // 没存过就是青绿、浅色。先定配色再定外观：换配色要重新装载一遍当前外观的主题
        let accent = service
            .setting(theme::ACCENT_SETTING)
            .ok()
            .flatten()
            .and_then(|text| theme::decode(&text))
            .unwrap_or(theme::Accent::Teal);
        if let Err(error) = theme::set_accent(accent, window, cx) {
            support::failure(format!("配色没有换上：{error}"), window, cx);
        }
        let chosen = service
            .setting(theme::APPEARANCE_SETTING)
            .ok()
            .flatten()
            .and_then(|text| theme::decode(&text))
            .unwrap_or(theme::Appearance::Light);
        theme::set_appearance(chosen, window, cx);
        // 系统的深浅色变了（例如到了傍晚自动切深色）：选了跟随系统才跟着变
        // 订阅跟着窗口活到窗口关闭
        window
            .observe_window_appearance(theme::follow_system_if_chosen)
            .detach();

        let mut shell = Self {
            service,
            hub,
            page: Page::Employees,
            sidebar_collapsed: false,
            group_generation: [0; NAV_GROUPS.len()],
            focus_handle,
            search,
            pages,
            counts: Counts::default(),
            startup_notes,
            reminder_banner_dismissed_at: None,
            last_backup: None,
            exit_prompt: false,
            exiting: false,
        };
        shell.refresh_counts(cx);
        // 关窗口（标题栏的 ×、Alt+F4、任务栏关闭）之前先问要不要备份。
        // 返回 false 窗口不关；外壳已经不在了（正常不会发生）才照常关。
        let asking = cx.weak_entity();
        window.on_window_should_close(cx, move |window, cx| {
            asking
                .update(cx, |shell, cx| shell.ask_before_exit(window, cx))
                .is_err()
        });
        // 通知要等窗口的内容挂好之后才能弹
        if !shell.startup_notes.is_empty() {
            cx.defer_in(window, |this, window, cx| {
                this.show_startup_notes(window, cx)
            });
        }
        shell
    }

    /// 换一种外观：浅色、深色或者跟随系统。选择存进界面设置，下次启动还是它。
    pub fn set_appearance(
        &mut self,
        mode: theme::Appearance,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        theme::set_appearance(mode, window, cx);
        if let Err(error) = self
            .service
            .set_setting(theme::APPEARANCE_SETTING, &theme::encode(mode))
        {
            support::failure(format!("外观的选择没有记住：{error}"), window, cx);
        }
        cx.notify();
    }

    /// 现在选的外观。
    pub fn appearance(&self, cx: &App) -> theme::Appearance {
        theme::appearance(cx)
    }

    /// 换一套配色（青绿 / 蓝色）。选择存进界面设置，下次启动还是它；外观选择不变。
    pub fn set_accent(
        &mut self,
        choice: theme::Accent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Err(error) = theme::set_accent(choice, window, cx) {
            support::failure(format!("配色没有换上：{error}"), window, cx);
            return;
        }
        if let Err(error) = self
            .service
            .set_setting(theme::ACCENT_SETTING, &theme::encode(choice))
        {
            support::failure(format!("配色的选择没有记住：{error}"), window, cx);
        }
        cx.notify();
    }

    /// 现在选的配色。
    pub fn accent(&self, cx: &App) -> theme::Accent {
        theme::accent(cx)
    }

    fn show_startup_notes(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        for note in std::mem::take(&mut self.startup_notes) {
            window.push_notification(Notification::warning(note), cx);
        }
    }

    /// 把输入焦点交给全局搜索框（快捷键 Ctrl K）。
    fn focus_search(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.search
            .update(cx, |search, cx| search.focus_handle(cx).focus(window, cx));
    }

    /// 重新取状态栏和提醒按钮上的数字，以及最近一份备份的时间。
    fn refresh_counts(&mut self, cx: &mut Context<Self>) {
        let counts = self
            .service
            .employees(&hr_app::EmployeeFilter::default())
            .and_then(|rows| {
                Ok(Counts {
                    total: rows.len(),
                    on_duty: self.service.on_duty_count()?,
                    reminders: self.service.reminders()?.len(),
                    failed: false,
                })
            })
            .unwrap_or(Counts {
                failed: true,
                ..Counts::default()
            });
        self.counts = counts;
        // 备份列表新的在前，第一份就是最近的；读不出来时当作没有备份，不影响别的数字
        self.last_backup = self.service.backups().ok().and_then(|backups| {
            backups
                .first()
                .and_then(|backup| backups::age_of(&backup.name, hr_domain::clock::today()))
        });
        cx.notify();
    }

    /// 当前页面。
    pub fn page(&self) -> Page {
        self.page
    }

    /// 侧栏是否折叠。
    pub fn sidebar_collapsed(&self) -> bool {
        self.sidebar_collapsed
    }

    /// 数据变更登记处（界面测试用）。
    pub fn hub(&self) -> &Entity<DataHub> {
        &self.hub
    }

    /// 全部页面（界面测试用；页面之间跳转也经过这里）。
    pub fn pages(&self) -> &Pages {
        &self.pages
    }

    /// 服务层（界面测试用：核对界面上的操作确实写进了数据库）。
    pub fn service(&self) -> &Arc<HrService> {
        &self.service
    }

    /// 当前登录的操作人。
    pub fn operator(&self) -> &str {
        self.service.operator()
    }

    /// 状态栏和退出询问里"上次备份"的那句话（界面测试用）。
    pub fn last_backup_text(&self) -> Option<&str> {
        self.last_backup.as_deref()
    }

    /// 切换页面。左侧菜单、面包屑、全局搜索都走这里。
    pub fn navigate(&mut self, page: Page, cx: &mut Context<Self>) {
        // 跨组跳转时让目标组的菜单重建开合状态（默认展开），
        // 这样从全局搜索、面包屑跳进一个收起的组，它的二级菜单会自动打开
        if page.group() != self.page.group()
            && let Some(ix) = page.group_index()
        {
            self.group_generation[ix] += 1;
        }
        // 首页的到期提醒横幅只留在首页：离开首页就收起，回来时提醒的条数变了才再出现
        // （使用者 2026-12-19：到期提醒可以收起）
        if self.page == Page::Employees && page != Page::Employees {
            self.reminder_banner_dismissed_at = Some(self.counts.reminders);
        }
        self.pages.refresh(page, cx);
        self.page = page;
        cx.notify();
    }

    /// 折叠或展开侧栏。
    pub fn toggle_sidebar(&mut self, cx: &mut Context<Self>) {
        self.sidebar_collapsed = !self.sidebar_collapsed;
        cx.notify();
    }

    /// 跳到一名员工的档案并打开指定的页签（提醒、合同、名册等页面点进来）。
    pub fn show_employee(&mut self, id: EmployeeId, tab: DetailTab, cx: &mut Context<Self>) {
        self.pages
            .employees
            .update(cx, |page, cx| page.open(id, tab, cx));
        self.navigate(Page::Employees, cx);
    }

    /// 按页面提出的请求跳转。页面不认识外壳，请求经 [`Go`] 交过来。
    fn go(&mut self, to: Go, window: &mut Window, cx: &mut Context<Self>) {
        match to {
            Go::Page(page) => self.navigate(page, cx),
            Go::Employee(id, tab) => self.show_employee(id, tab, cx),
            Go::StatusChange(id) => {
                // 让状态变动页选中这个人，再切过去
                self.pages
                    .status_change
                    .update(cx, |page, cx| page.pick(id, window, cx));
                self.navigate(Page::StatusChanges, cx);
            }
            Go::SalaryStandard(id) => {
                // 让薪酬标准页选中这个人，再切过去（空壳页只记下编号，WP27 做成真的选中）
                self.pages
                    .salary_standards
                    .update(cx, |page, cx| page.pick(id, window, cx));
                self.navigate(Page::SalaryStandards, cx);
            }
        }
    }

    fn on_search_event(&mut self, event: &InputEvent, window: &mut Window, cx: &mut Context<Self>) {
        // 只有按下回车才搜索：输入过程中不跳页、不筛选
        let InputEvent::PressEnter { .. } = event else {
            return;
        };
        let keyword = self.search.read(cx).value().to_string();
        if keyword.trim().is_empty() {
            return;
        }
        self.pages
            .employees
            .update(cx, |page, cx| page.search(&keyword, window, cx));
        self.navigate(Page::Employees, cx);
    }

    // --- 渲染 ---------------------------------------------------------------

    fn render_title_bar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        TitleBar::new()
            .child(app_mark(cx))
            .child(div().text_sm().font_semibold().child(APP_NAME.to_string()))
            .child(
                div()
                    .text_sm()
                    .text_color(theme.muted_foreground)
                    .child(APP_TAGLINE.to_string()),
            )
            .child(div().flex_1())
            .child(self.render_appearance_controls(cx))
    }

    /// 左侧菜单：一级是模块，点组名展开或收起；二级是页面。
    ///
    /// 折叠成图标栏时放不下组名，改为直接平铺各页面，保证每个页面都点得到；
    /// 每个模块的第一项上面留一点间距，看得出图标是按模块分组的。
    fn render_sidebar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        let collapsed = self.sidebar_collapsed;
        let items: Vec<SidebarMenuItem> = if collapsed {
            let mut items = Vec::new();
            for (group_ix, group) in NAV_GROUPS.iter().enumerate() {
                for (page_ix, page) in group.items.iter().enumerate() {
                    let item = self.render_page_item(*page, &theme, cx);
                    if page_ix == 0 && group_ix > 0 {
                        items.push(item.mt_2());
                    } else {
                        items.push(item);
                    }
                }
            }
            items
        } else {
            NAV_GROUPS
                .iter()
                .enumerate()
                .map(|(ix, group)| self.render_group(ix, group, &theme, cx))
                .collect()
        };

        Sidebar::new("sidebar")
            .w(metrics::SIDEBAR_WIDTH)
            .collapsible(true)
            .collapsed(collapsed)
            .header(self.render_brand(cx))
            .child(SidebarMenu::new().children(items))
    }

    /// 一级菜单：模块名 + 展开箭头，点它切换展开 / 收起。
    fn render_group(
        &self,
        ix: usize,
        group: &NavGroup,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> SidebarMenuItem {
        let is_current = group.label == self.page.group();
        // 组件库只在首次创建时采用"默认展开"，之后记住用户的开合操作。
        // 所以每次跨组进入这里，编号里的代数都会变（见 `navigate`），开合状态随之重建，
        // 收起的组就会按"当前组默认展开"重新打开；没有进入的组编号不变，保留用户的状态。
        let id = format!("nav-group-{ix}-{}", self.group_generation[ix]);
        if let [page] = group.items
            && group.is_leaf()
        {
            // 只有一个页面、又和模块同名的（组织与岗位）：一级项直接就是这一页，点它就进去，
            // 不再套一层只有一项的二级菜单。样子和别的一级项一样（主文字色、半粗），当前页用强调色。
            let color = if is_current {
                theme.link
            } else {
                theme.foreground
            };
            return SidebarMenuItem::new(group.label)
                .id(page.id())
                .icon(Icon::new(group.icon).text_color(color))
                .label_style(nav_label_style(color, FontWeight::SEMIBOLD))
                .active(is_current)
                .on_click(cx.listener(move |this, _, _, cx| this.navigate(*page, cx)));
        }
        if group.items.is_empty() {
            // 还没有页面的模块（登记了一级、页面还没做，例如 2026-12-26 之前的"社保"）：整项用次要色放灰，
            // 只作提示，不能点。现在六组都有页面，这条分支留给以后新登记的模块。
            // 不能靠组件库的"禁用"变灰：颜色是写在名称和图标自己身上的（见 `nav_label_style`）
            let muted = theme.muted_foreground;
            return SidebarMenuItem::new(group.label)
                .id(id)
                .icon(Icon::new(group.icon).text_color(muted))
                .label_style(nav_label_style(muted, FontWeight::NORMAL))
                .when_some(group.tag, |item, tag| {
                    item.suffix(move |_, _| {
                        div().text_xs().text_color(muted).child(tag.to_string())
                    })
                })
                .disable(true);
        }
        // 一级用主文字色，和下面二级菜单的次要色区分开；当前所在的模块用强调色
        let color = if is_current {
            theme.link
        } else {
            theme.foreground
        };
        SidebarMenuItem::new(group.label)
            .id(id)
            .icon(Icon::new(group.icon).text_color(color))
            .label_style(nav_label_style(color, FontWeight::SEMIBOLD))
            .default_open(is_current)
            .click_to_toggle(true)
            .children(
                group
                    .items
                    .iter()
                    .map(|page| self.render_page_item(*page, theme, cx)),
            )
    }

    /// 二级菜单：一个页面。选中的页面用强调色加粗，底色由组件库按主题铺淡色。
    fn render_page_item(
        &self,
        page: Page,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> SidebarMenuItem {
        let active = self.page == page;
        let (color, weight) = if active {
            (theme.link, FontWeight::SEMIBOLD)
        } else {
            (theme.sidebar_foreground, FontWeight::NORMAL)
        };
        SidebarMenuItem::new(page.title())
            .id(page.id())
            .icon(Icon::new(page.icon()).text_color(color))
            .label_style(nav_label_style(color, weight))
            .active(active)
            .on_click(cx.listener(move |this, _, _, cx| this.navigate(page, cx)))
    }

    /// 侧栏顶部的品牌区：标志、系统名、说明、折叠按钮。折叠后只留标志和折叠按钮。
    fn render_brand(&self, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme().clone();
        let toggle = SidebarToggleButton::new()
            .collapsed(self.sidebar_collapsed)
            .accessibility_label("折叠或展开左侧菜单")
            .on_click(cx.listener(|this, _, _, cx| this.toggle_sidebar(cx)));
        if self.sidebar_collapsed {
            return div()
                .w_full()
                .v_flex()
                .items_center()
                .gap_2()
                .pt_3()
                .px_2()
                .child(app_mark(cx))
                .child(toggle)
                .into_any_element();
        }
        div()
            .w_full()
            .h_flex()
            .items_center()
            .gap_3()
            .px_3()
            .pt_4()
            .pb_2()
            .child(app_mark(cx))
            .child(
                div()
                    .v_flex()
                    .flex_1()
                    .min_w_0()
                    .child(
                        div()
                            .text_size(px(17.))
                            .line_height(px(22.))
                            .font_semibold()
                            .child(APP_NAME.to_string()),
                    )
                    .child(
                        div()
                            .text_xs()
                            .text_color(theme.muted_foreground)
                            .child(APP_TAGLINE.to_string()),
                    ),
            )
            .child(toggle)
            .into_any_element()
    }

    /// 面包屑栏：当前位置在左，全局搜索、到期提醒、操作人在右。
    fn render_header_bar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        let page = self.page;
        let group = page.group();
        let home = Page::home(group);
        // 和模块同名的那个页面（组织与岗位）：面包屑只有一级，不用再点一次
        let crumbs = if page.is_whole_group() {
            Breadcrumb::new().child(BreadcrumbItem::new(group.to_string()).disabled(true))
        } else {
            Breadcrumb::new()
                .child(
                    BreadcrumbItem::new(group.to_string())
                        .disabled(home.is_none())
                        .on_click(cx.listener(move |this, _, _, cx| {
                            if let Some(home) = home {
                                this.navigate(home, cx);
                            }
                        })),
                )
                .child(BreadcrumbItem::new(page.title().to_string()))
        };
        div()
            .h_flex()
            .items_center()
            .gap_3()
            .h(metrics::HEADER_BAR_HEIGHT)
            .flex_shrink_0()
            .px_5()
            .border_b_1()
            .border_color(theme.border)
            .child(crumbs)
            .child(div().flex_1())
            .child(
                div().w(px(280.)).child(
                    standard_input(&self.search)
                        .id(SEARCH_ID)
                        .prefix(Icon::new(IconName::Search))
                        // 键帽画成按键的样子，一眼看出是快捷键而不是输入框里的文字
                        .suffix(Kbd::label("Ctrl K").appearance(true)),
                ),
            )
            .child(
                // 橙色的数字只表示"提醒"，符合规范里语义色的约定
                Button::new(REMINDERS_ID)
                    .ghost()
                    .h(metrics::CONTROL_HEIGHT)
                    .icon(Icon::new(IconName::Bell).with_size(px(18.)))
                    .label("到期提醒")
                    .when(self.counts.reminders > 0, |button| {
                        button.child(Tag::warning().child(self.counts.reminders.to_string()))
                    })
                    .on_click(cx.listener(|this, _, _, cx| this.navigate(Page::Reminders, cx))),
            )
            .child(
                div()
                    .text_sm()
                    .text_color(theme.muted_foreground)
                    .child(format!("操作人：{}", self.operator())),
            )
    }

    /// 状态栏：左边是人数和上次备份的时间，右边是数据文件的位置和版本号。
    fn render_status_bar(&self) -> impl IntoElement {
        let mut bar = StatusBar::new();
        if self.exiting {
            // 退出时的备份正在后台做，做完窗口就关了；数据大的时候让人知道程序没卡住
            bar = bar.left("正在备份数据，请稍候…");
        } else if self.counts.failed {
            bar = bar.left("人数暂时取不到，请看页面里的说明");
        } else {
            bar = bar
                .left(format!("共 {} 人", self.counts.total))
                .left(format!("在职 {} 人", self.counts.on_duty))
                .left(self.last_backup.as_deref().map_or_else(
                    || "还没有备份".to_string(),
                    |last| format!("上次备份：{last}"),
                ));
        }
        // 数据文件的完整路径很长，窄窗口里放不下：中间省略，鼠标停上去看全称
        let full_path = self.service.data_dir().display().to_string();
        let short_path = middle_ellipsis(&full_path, 46);
        let version: SharedString = APP_VERSION.into();
        bar.right(
            div()
                .id(STATUS_PATH_ID)
                .test_support()
                .tooltip({
                    let full_path = full_path.clone();
                    move |window, cx| Tooltip::new(full_path.clone()).build(window, cx)
                })
                .child(format!("数据文件：{short_path}")),
        )
        .right(version)
    }

    fn render_page(&self, cx: &App) -> AnyElement {
        self.pages.view(self.page, cx)
    }

    /// 首页要不要显示到期提醒的横幅：有提醒、在首页、这次没有被关掉（界面测试也用它核对）。
    pub fn reminder_banner_shown(&self) -> bool {
        self.page == Page::Employees
            && self.counts.reminders > 0
            && self.reminder_banner_dismissed_at != Some(self.counts.reminders)
    }

    /// 关掉首页的到期提醒横幅；提醒的条数变了之后会重新出现。
    fn dismiss_reminder_banner(&mut self, cx: &mut Context<Self>) {
        self.reminder_banner_dismissed_at = Some(self.counts.reminders);
        cx.notify();
    }

    /// 首页顶部的到期提醒横幅：一行提示，"查看提醒"和关闭都放在提示条里面。
    ///
    /// 组件库的提示条没有放操作按钮的位置，所以两个按钮叠放在提示条右端，提示条自己留出右边的
    /// 内边距，文字不会被按钮压住。提示条自己不登记给测试定位，所以外面套一层登记过的容器。
    fn render_reminder_banner(&self, cx: &mut Context<Self>) -> AnyElement {
        let message = format!(
            "到期提醒：有 {} 条到期的事（合同到期、资格证到期、临近退休），请尽早处理。",
            self.counts.reminders
        );
        div()
            .id("reminder-banner-row")
            .test_support()
            .flex_shrink_0()
            .px_5()
            .pt_3()
            .child(
                div()
                    .relative()
                    .w_full()
                    .child(
                        Alert::warning("reminder-banner", message)
                            .banner()
                            .rounded(cx.theme().radius)
                            .pr(BANNER_RESERVED),
                    )
                    .child(
                        div()
                            .absolute()
                            .top_0()
                            .bottom_0()
                            .right(BANNER_INSET)
                            .h_flex()
                            .items_center()
                            .gap_3()
                            .child(
                                Button::new("reminder-banner-open")
                                    .label("查看提醒")
                                    .h(metrics::INLINE_CONTROL_HEIGHT)
                                    .px_3()
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.navigate(Page::Reminders, cx)
                                    })),
                            )
                            .child(
                                Button::new("close")
                                    .icon(Icon::new(IconName::Close))
                                    .accessibility_label("收起到期提醒")
                                    .ghost()
                                    .xsmall()
                                    .flex_shrink_0()
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.dismiss_reminder_banner(cx)
                                    })),
                            ),
                    ),
            )
            .into_any_element()
    }
}

/// 到期提醒横幅里，按钮层离提示条右边缘的距离：和组件库提示条自身的左右内边距一样，
/// 关闭按钮正好落在提示条自己的关闭按钮原来的位置上。
const BANNER_INSET: gpui_kit::Pixels = px(16.);
/// 到期提醒横幅的提示条要给右边两个按钮留出的宽度：
/// "查看提醒"按钮（4 个字 56px + 两侧各 12px 内边距 = 80px）+ 间距 12px + 关闭按钮约 20px
/// + 8px 余量，再加按钮层离右边缘的 16px。
const BANNER_RESERVED: gpui_kit::Pixels = px(136.);

/// 应用标志：圆角色块里一个"人员"图标，颜色取主题的强调色。
fn app_mark(cx: &App) -> impl IntoElement {
    let theme = cx.theme();
    div()
        .flex_shrink_0()
        .size(px(28.))
        .rounded(theme.radius * 0.75)
        .bg(theme.accent)
        .text_color(theme.accent_foreground)
        .flex()
        .items_center()
        .justify_center()
        .child(Icon::new(IconName::Users).with_size(px(16.)))
}

/// 路径太长时中间用省略号：留开头的盘符和前一两级目录，以及最后几级目录和文件名。
///
/// 省略号落在路径分隔符上，不会把一个目录名切成两半（所以结果可能比 `limit` 多出一两个字符）；
/// 按字符数（不是字节）算，中文目录名不会被切成半个字。
fn middle_ellipsis(text: &str, limit: usize) -> String {
    let chars: Vec<char> = text.chars().collect();
    if chars.len() <= limit {
        return text.to_string();
    }
    let is_separator = |ch: char| ch == '\\' || ch == '/';
    let collect = |from: usize, to: usize| -> String { chars[from..to].iter().collect() };
    // 开头最多留 limit 的三分之一，截在它前面最近的一个分隔符之前（至少留下盘符两个字符）
    let head = (0..=limit / 3)
        .rev()
        .find(|&ix| is_separator(chars[ix]))
        .unwrap_or(limit / 3)
        .max(2);
    // 结尾从后面那一段的第一个分隔符开始
    let tail_from = chars.len() - (limit - head).min(chars.len() - head - 1);
    let tail = (tail_from..chars.len().saturating_sub(1))
        .find(|&ix| is_separator(chars[ix]))
        .unwrap_or(tail_from)
        .max(head + 1);
    format!("{}…{}", collect(0, head), collect(tail, chars.len()))
}

/// 菜单名称的样式：只定颜色和字重，其余沿用组件库的默认值。
///
/// 颜色写在名称和图标自己身上，而不靠组件库在悬停、选中时改文字色——
/// 组件库的悬停和选中共用一组颜色，文字色跟着变的话，一项从"选中"变回"普通"时
/// 引擎会残留悬停时的文字色，整行文字会看不见。
fn nav_label_style(color: Hsla, weight: FontWeight) -> StyleRefinement {
    StyleRefinement::default()
        .text_color(color)
        .font_weight(weight)
}

impl Focusable for AppShell {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl Render for AppShell {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        div()
            .key_context(KEY_CONTEXT)
            .track_focus(&self.focus_handle)
            .on_action(cx.listener(|this, _: &FocusGlobalSearch, window, cx| {
                this.focus_search(window, cx);
            }))
            .v_flex()
            .size_full()
            .bg(theme.background)
            .text_color(theme.foreground)
            .child(self.render_title_bar(cx))
            .child(
                div()
                    .h_flex()
                    .flex_1()
                    .min_h_0()
                    .child(self.render_sidebar(cx))
                    .child(
                        // h_flex 默认把子元素纵向居中而不是撑满，所以这一列要自己要满高度，
                        // 否则面包屑栏会浮在窗口中部、下面的内容被挤出窗口
                        div()
                            .v_flex()
                            .flex_1()
                            .h_full()
                            .min_w_0()
                            .min_h_0()
                            .child(self.render_header_bar(cx))
                            // 设计方案 5.4：进入系统时在首页用横幅提示到期的事，点开进入列表
                            .when(self.reminder_banner_shown(), |column| {
                                column.child(self.render_reminder_banner(cx))
                            })
                            .child(
                                div()
                                    .id(PAGE_HOST_ID)
                                    .test_support()
                                    .flex_1()
                                    .min_h_0()
                                    .p_5()
                                    .child(self.render_page(cx)),
                            )
                            .child(self.render_status_bar()),
                    ),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::middle_ellipsis;

    #[test]
    fn short_paths_are_left_alone() {
        assert_eq!(
            middle_ellipsis("D:\\人事资料\\data", 20),
            "D:\\人事资料\\data"
        );
    }

    #[test]
    fn long_paths_are_cut_at_a_separator_in_the_middle() {
        // 47 个字符，上限 46：开头留到 terry，省略号后面从 Local 那一级开始，
        // 前后两段都是完整的目录名（路径是编造的，不用本机的用户名）
        assert_eq!(
            middle_ellipsis(
                "C:\\Users\\terry\\AppData\\Local\\Temp\\hr_sys_v2\\data",
                46
            ),
            "C:\\Users\\terry…\\Local\\Temp\\hr_sys_v2\\data"
        );
    }

    #[test]
    fn cutting_never_splits_a_chinese_folder_name() {
        assert_eq!(
            middle_ellipsis("D:\\人事资料\\花名册\\数据\\data", 12),
            "D:…\\数据\\data"
        );
        assert_eq!(
            middle_ellipsis("D:\\人事资料\\花名册\\数据\\data", 8),
            "D:…\\data"
        );
        // 没有分隔符时按字符数截
        assert_eq!(
            middle_ellipsis("abcdefghijklmnopqrstuvwxyz", 10),
            "abc…tuvwxyz"
        );
    }
}
