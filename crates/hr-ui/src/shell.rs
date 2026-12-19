//! 应用外壳：标题栏 + 左侧菜单 + 面包屑栏 + 内容区 + 状态栏。
//!
//! 规范约定不用标签页，页面切换靠左侧菜单和面包屑；已打开的页面实体一直保留，切回去时状态还在。
//! 左侧菜单是两级树：一级（模块）可折叠，二级是页面。
//!
//! 所有页面共用一个服务层和一个数据变更登记处（[`DataHub`]）：哪个页面改了数据，
//! 其余页面自动重新取数，页面之间不互相引用。

use std::rc::Rc;
use std::sync::Arc;

use gpui_kit::assets::IconName;
use gpui_kit::component::alert::Alert;
use gpui_kit::component::breadcrumb::{Breadcrumb, BreadcrumbItem};
use gpui_kit::component::button::{Button, ButtonCustomVariant, ButtonVariants as _};
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::kbd::Kbd;
use gpui_kit::component::notification::Notification;
use gpui_kit::component::sidebar::{Sidebar, SidebarMenu, SidebarMenuItem, SidebarToggleButton};
use gpui_kit::component::status_bar::StatusBar;
use gpui_kit::component::tag::Tag;
use gpui_kit::component::{ActiveTheme, Icon, Sizable, StyledExt, Theme, TitleBar, WindowExt};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, App, AppContext, Context, Entity, FocusHandle, Focusable, FontWeight, Hsla,
    InteractiveElement, IntoElement, KeyBinding, ParentElement, Render, SharedString,
    StyleRefinement, Styled, TestSupportExt, Window, div, px,
};

use hr_app::{EmployeeId, HrService};

use crate::metrics::{self, standard_button, title_button};
use crate::nav::{NAV_GROUPS, NavGroup, Page};
use crate::pages::{DetailTab, Pages};
use crate::support::{self, DataHub, Go};
use crate::theme;

/// 应用名称（标题栏、侧栏品牌区）。
const APP_NAME: &str = "HR_SYS";
/// 标题栏和侧栏品牌区里跟在应用名后面的说明。
const APP_TAGLINE: &str = "人事管理系统";
/// 程序版本（状态栏）。
const APP_VERSION: &str = "v0.1.0";
/// 标题栏里三个外观按钮的元素编号：浅色、深色、跟随系统。
const APPEARANCE_IDS: [&str; 3] = ["theme-light", "theme-dark", "theme-system"];
/// 全局搜索框的元素编号。
const SEARCH_ID: &str = "global-search";
/// 到期提醒按钮的元素编号。
const REMINDERS_ID: &str = "open-reminders";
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
        let search = cx
            .new(|cx| InputState::new(window, cx).placeholder("搜索姓名、工号，回车跳到员工档案"));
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
        // 任何页面改了数据，状态栏的数字和提醒按钮上的条数跟着更新
        cx.observe(&hub, |this, _, cx| this.refresh_counts(cx))
            .detach();
        // 上次选的外观（浅色、深色、跟随系统）存在界面设置里，启动时按它来；没存过就是浅色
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
        };
        shell.refresh_counts(cx);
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

    /// 重新取状态栏和提醒按钮上的数字。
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

    /// 切换页面。左侧菜单、面包屑、全局搜索都走这里。
    pub fn navigate(&mut self, page: Page, cx: &mut Context<Self>) {
        // 跨组跳转时让目标组的菜单重建开合状态（默认展开），
        // 这样从全局搜索、面包屑跳进一个收起的组，它的二级菜单会自动打开
        if page.group() != self.page.group()
            && let Some(ix) = page.group_index()
        {
            self.group_generation[ix] += 1;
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
        let chosen = theme::appearance(cx);
        let buttons: [AnyElement; 3] = [
            self.appearance_button(theme::Appearance::Light, IconName::Sun, chosen, cx),
            self.appearance_button(theme::Appearance::Dark, IconName::Moon, chosen, cx),
            self.appearance_button(theme::Appearance::System, IconName::SunMoon, chosen, cx),
        ];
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
            .child(
                // 标题栏整条登记成了窗口拖动区，真实鼠标按在这条栏上会被系统当作
                // "拖动标题栏"，点击到不了按钮（键盘 Tab 聚焦后回车不受影响）。
                // 给这一小块加"遮挡"（occlude）：命中测试不再包含下层的拖动区，
                // 这块区域就还是普通的客户区，鼠标点击正常落到按钮上。
                div()
                    .h_flex()
                    .items_center()
                    .gap_1()
                    .occlude()
                    .child(
                        div()
                            .mr_1()
                            .text_xs()
                            .text_color(theme.muted_foreground)
                            .child("外观"),
                    )
                    .children(buttons),
            )
    }

    /// 标题栏里的一个外观按钮；选中的那一个用强调色底，其余是透明的图标按钮。
    fn appearance_button(
        &self,
        mode: theme::Appearance,
        icon: IconName,
        chosen: theme::Appearance,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = cx.theme();
        let current = mode == chosen;
        let tooltip: SharedString = if current {
            format!("{}（当前）", mode.label()).into()
        } else {
            format!("换成{}", mode.label()).into()
        };
        let icon = Icon::new(icon).text_color(if current {
            theme.accent_foreground
        } else {
            theme.muted_foreground
        });
        let button = title_button(APPEARANCE_IDS[appearance_index(mode)])
            .icon(icon)
            .tooltip(tooltip)
            .on_click(
                cx.listener(move |this, _, window, cx| this.set_appearance(mode, window, cx)),
            );
        if current {
            button
                .custom(
                    ButtonCustomVariant::new(cx)
                        .color(theme.accent)
                        .foreground(theme.accent_foreground)
                        .hover(theme.accent.opacity(0.85))
                        .active(theme.accent),
                )
                .into_any_element()
        } else {
            button.into_any_element()
        }
    }

    /// 左侧菜单：一级是模块，点组名展开或收起；二级是页面。
    ///
    /// 折叠成图标栏时放不下组名，改为直接平铺各页面，保证每个页面都点得到。
    fn render_sidebar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        let collapsed = self.sidebar_collapsed;
        let items: Vec<SidebarMenuItem> = if collapsed {
            NAV_GROUPS
                .iter()
                .flat_map(|group| group.items.iter())
                .map(|page| self.render_page_item(*page, &theme, cx))
                .collect()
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
        // 一级用主文字色，和下面二级菜单的次要色区分开；当前所在的模块用强调色
        let color = if is_current {
            theme.link
        } else {
            theme.foreground
        };
        let header = SidebarMenuItem::new(group.label)
            .id(id)
            .icon(Icon::new(group.icon).text_color(color))
            .label_style(nav_label_style(color, FontWeight::SEMIBOLD))
            .when_some(group.tag, |item, tag| {
                item.suffix(move |_, _| Tag::secondary().child(tag.to_string()))
            });
        if group.items.is_empty() {
            // 还没有页面的模块（第 2 期）：只作提示，不能点
            return header.disable(true);
        }
        header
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
        div()
            .h_flex()
            .items_center()
            .gap_3()
            .h(metrics::HEADER_BAR_HEIGHT)
            .flex_shrink_0()
            .px_5()
            .border_b_1()
            .border_color(theme.border)
            .child(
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
                    .child(BreadcrumbItem::new(page.title().to_string())),
            )
            .child(div().flex_1())
            .child(
                div().w(px(300.)).child(
                    Input::new(&self.search)
                        .id(SEARCH_ID)
                        .prefix(Icon::new(IconName::Search))
                        .suffix(Kbd::label("Ctrl K")),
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

    fn render_status_bar(&self) -> impl IntoElement {
        let mut bar = StatusBar::new();
        if self.counts.failed {
            bar = bar.left("人数暂时取不到，请看页面里的说明");
        } else {
            bar = bar
                .left(format!("共 {} 人", self.counts.total))
                .left(format!("在职 {} 人", self.counts.on_duty));
        }
        bar.right(format!("数据文件：{}", self.service.data_dir().display()))
            .right(APP_VERSION)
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

    /// 首页顶部的到期提醒横幅：一句说明、一个"查看提醒"按钮、一个关闭。
    ///
    /// 组件库的提示条自己不登记给测试定位，所以外面套一层登记过的容器。
    fn render_reminder_banner(&self, cx: &mut Context<Self>) -> AnyElement {
        let message = format!(
            "有 {} 条到期的事（合同到期、资格证到期、临近退休），请尽早处理。",
            self.counts.reminders
        );
        div()
            .id("reminder-banner-row")
            .test_support()
            .h_flex()
            .items_center()
            .gap_3()
            .flex_shrink_0()
            .px_5()
            .pt_3()
            .child(
                div().flex_1().min_w_0().child(
                    Alert::warning("reminder-banner", message)
                        .title("到期提醒")
                        .on_close(cx.listener(|this, _, _, cx| this.dismiss_reminder_banner(cx))),
                ),
            )
            .child(
                standard_button("reminder-banner-open")
                    .label("查看提醒")
                    .on_click(cx.listener(|this, _, _, cx| this.navigate(Page::Reminders, cx))),
            )
            .into_any_element()
    }
}

/// 应用标志：圆角色块里一个"人员"图标，颜色取主题的强调色。
/// 三种外观在 [`APPEARANCE_IDS`] 里的下标。
fn appearance_index(mode: theme::Appearance) -> usize {
    match mode {
        theme::Appearance::Light => 0,
        theme::Appearance::Dark => 1,
        theme::Appearance::System => 2,
    }
}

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
