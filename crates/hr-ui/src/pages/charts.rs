//! "分析图表"页：人员结构、工资、社保公积金三组图表。
//!
//! 界面只做取数和摆图，全部汇总口径在共用底座里：分月序列用 `hr-domain::report::by_month`
//! （"全体"一行），按部门用 `summarize`，按险种用 `social_by_kind`，人员分桶用
//! `person_stats` + `count_by`。绘制在 [`view`]（同目录的 `charts/view.rs`）。
//!
//! 取数的性能口径：`pay_facts` 每次都对编辑中的月份现算一遍（月份多、人多时有感），
//! 所以事实缓存在页面实体里，只有起止月份变了才重取；组织范围、"只看已封账"变了
//! 只拿同一份事实重新调领域层的纯函数。

mod view;

use std::collections::HashSet;
use std::sync::Arc;

use gpui_kit::component::IndexPath;
use gpui_kit::component::input::{InputEvent, InputState};
use gpui_kit::component::select::{SelectEvent, SelectState};
use gpui_kit::{App, AppContext as _, Context, Entity, Window};

use hr_app::HrService;
use hr_domain::dates::YearMonth;
use hr_domain::model::DepartmentId;
use hr_domain::model::codes::status;
use hr_domain::money::format_cents;
use hr_domain::report::{
    HeadcountDimension, MonthFacts, PersonStatRow, ReportCell, ReportDimension, ReportFilter,
    ReportMeasure, SocialSide, by_month, col, count_by, social_by_kind, summarize,
};

use crate::support::{self, Bridge, Choice, DataHub, Navigator, SearchableNames};

/// 组织范围下拉的第一项：不限部门。
const ALL_DEPARTMENTS: &str = "全部部门";
/// 人员范围"在职"的编码（和档案的在岗状态编码一致）。
const SCOPE_ON_DUTY: &str = "on_duty";
/// 人员范围"全部"的编码：不筛状态，离职、退休的也数进来。
const SCOPE_ALL: &str = "all";
/// 起始月份晚于结束月份的提示（筛选卡片下面横幅的原话）。
const PERIOD_ERROR: &str = "起始月份不能晚于结束月份，请修正上面的期间。";

/// 一张图的静态配置：编号、标题、口径副标题、画法、所属分组。
pub(super) struct ChartSpec {
    /// 元素编号（容器 `<id>`、图 `<id>-plot`、说明行 `<id>-caption`、空状态 `<id>-empty`）。
    pub(super) id: &'static str,
    pub(super) title: &'static str,
    /// 标题旁边的一句口径说明。
    pub(super) subtitle: &'static str,
    pub(super) kind: ChartKind,
    pub(super) group: Group,
}

/// 一张图画成什么样。
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum ChartKind {
    /// 竖向柱状图。
    Bars,
    /// 横向条形图（部门名、学历名这类长类目）。
    BarsHorizontal,
    /// 饼图（构成）。
    Pie,
}

/// 图表分组：筛选条件各管各的。
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Group {
    /// 人员结构：只受"人员范围"影响，与期间、组织范围无关。
    Headcount,
    /// 工资：受期间、组织范围、"只看已封账"影响。
    Pay,
    /// 社保公积金：同工资。
    Social,
}

impl Group {
    /// 分区标题。
    pub(super) fn title(self) -> &'static str {
        match self {
            Group::Headcount => "人员结构（截至今天）",
            Group::Pay => "工资",
            Group::Social => "社保公积金",
        }
    }
}

/// 全部图表。一次一种口径一张图（组件库一张图只有一条数据系列），要对比两个口径就并排放两张。
pub(super) const CHARTS: [ChartSpec; 17] = [
    // ---- 人员结构（截至今天） ----
    ChartSpec {
        id: "chart-department-headcount",
        title: "各部门人数",
        subtitle: "按人员档案的当前部门",
        kind: ChartKind::BarsHorizontal,
        group: Group::Headcount,
    },
    ChartSpec {
        id: "chart-category-pie",
        title: "人员类别构成",
        subtitle: "按人员档案的当前类别",
        kind: ChartKind::Pie,
        group: Group::Headcount,
    },
    ChartSpec {
        id: "chart-age-bands",
        title: "年龄段分布",
        subtitle: "按周岁分固定五档",
        kind: ChartKind::Bars,
        group: Group::Headcount,
    },
    ChartSpec {
        id: "chart-gender-pie",
        title: "性别构成",
        subtitle: "按人员档案的性别",
        kind: ChartKind::Pie,
        group: Group::Headcount,
    },
    ChartSpec {
        id: "chart-education",
        title: "最高学历分布",
        subtitle: "取教育记录里层次最高的一条",
        kind: ChartKind::BarsHorizontal,
        group: Group::Headcount,
    },
    ChartSpec {
        id: "chart-status",
        title: "在岗状态分布",
        subtitle: "人员范围选“在职”时只有一根柱子",
        kind: ChartKind::Bars,
        group: Group::Headcount,
    },
    // ---- 工资 ----
    ChartSpec {
        id: "chart-monthly-gross",
        title: "逐月应发工资",
        subtitle: "只画有工资表的月份",
        kind: ChartKind::Bars,
        group: Group::Pay,
    },
    ChartSpec {
        id: "chart-monthly-net",
        title: "逐月实发工资",
        subtitle: "只画有工资表的月份",
        kind: ChartKind::Bars,
        group: Group::Pay,
    },
    ChartSpec {
        id: "chart-monthly-tax",
        title: "逐月个税",
        subtitle: "只画有工资表的月份",
        kind: ChartKind::Bars,
        group: Group::Pay,
    },
    ChartSpec {
        id: "chart-monthly-cost",
        title: "逐月费用合计",
        subtitle: "应发工资 + 社保公积金（单位）",
        // 用柱状图不用面积图：组件库的面积图纵轴刻度不取整，会画出 497,750 / 331,833 这种数
        // （2026-12-26 真实窗口截图）；柱状图的刻度是整数（柱状图和面积图的取刻度方式不同）
        kind: ChartKind::Bars,
        group: Group::Pay,
    },
    ChartSpec {
        id: "chart-department-gross-pie",
        title: "各部门应发工资占比",
        subtitle: "按该月月末所在部门归集",
        kind: ChartKind::Pie,
        group: Group::Pay,
    },
    ChartSpec {
        id: "chart-department-net",
        title: "各部门实发工资",
        subtitle: "按该月月末所在部门归集",
        kind: ChartKind::BarsHorizontal,
        group: Group::Pay,
    },
    // ---- 社保公积金 ----
    ChartSpec {
        id: "chart-monthly-social-unit",
        title: "逐月单位缴纳",
        subtitle: "按参保记录现算，计发与否都算",
        kind: ChartKind::Bars,
        group: Group::Social,
    },
    ChartSpec {
        id: "chart-monthly-social-person",
        title: "逐月个人缴纳",
        subtitle: "工资表“代扣代缴合计”口径，只有计发行有数",
        kind: ChartKind::Bars,
        group: Group::Social,
    },
    ChartSpec {
        id: "chart-social-unit-by-kind",
        title: "单位缴纳按险种构成",
        subtitle: "按参保记录现算",
        kind: ChartKind::Pie,
        group: Group::Social,
    },
    ChartSpec {
        id: "chart-social-person-by-kind",
        title: "个人缴纳按险种构成",
        subtitle: "参保口径，和工资表的代扣口径可能有差别",
        kind: ChartKind::Pie,
        group: Group::Social,
    },
    ChartSpec {
        id: "chart-department-social-unit",
        title: "各部门单位缴纳",
        subtitle: "按该月月末所在部门归集",
        kind: ChartKind::BarsHorizontal,
        group: Group::Social,
    },
];

/// 一张图此刻的数据与说明。
pub(super) struct ChartData {
    /// 类目文字 + 数值（金额单位"分"，人数是人数）。
    pub(super) points: Vec<(String, i64)>,
    /// 说明行的文字，也是测试断言的落点："合计 X 元" / "共 N 人"。
    pub(super) caption: String,
}

/// "分析图表"页。
pub struct ChartsPage {
    /// 服务层句柄；空壳阶段还没有取数，界面实现时直接用（公开成字段，界面测试也读得到）。
    pub service: Arc<HrService>,
    /// 数据变化登记处：别的页面改了数据，这里要重新取数时用它。
    pub hub: Entity<DataHub>,
    /// 跳转出口。
    nav: Navigator,
    /// 起始月份（输入框 + 年历按钮）。
    pub from: Entity<support::MonthFieldState>,
    /// 结束月份。
    pub to: Entity<support::MonthFieldState>,
    /// 组织范围下拉（带搜索，第一项"全部部门"）。
    pub department: Entity<SelectState<SearchableNames>>,
    /// 下拉里的部门（编号 + 显示文字，顺序与下拉一致；第一项"全部部门"不在这里）。
    departments: Vec<(DepartmentId, String)>,
    /// 只看已封账的月份。
    pub closed_only: bool,
    /// 人员范围（在职 / 全部），只影响"人员结构"那组。
    pub scope: Choice,
    /// 缓存的工资社保事实：起止月份没变就不重取（`pay_facts` 对编辑中的月份现算）。
    facts: Option<Arc<Vec<MonthFacts>>>,
    /// `facts` 对应的起止月份。
    facts_span: Option<(YearMonth, YearMonth)>,
    /// 库里有没有（未作废的）工资月份：没有时年月栏是空的，期间说明直接说还没有工资表。
    has_pay_months: bool,
    /// 人员统计行（未作废的员工，DataHub 变化时重取）。
    person_rows: Arc<Vec<PersonStatRow>>,
    /// 当前生效的筛选（上次重算时存下，给测试读）。
    filter: ReportFilter,
    /// 人员范围此刻是不是"全部"。
    scope_all: bool,
    /// 起始晚于结束、取数失败这类问题；有问题时工资、社保两组改成空状态。
    problem: Option<String>,
    /// 筛选卡片下面的期间说明。
    summary: String,
    /// 每张图的数据与说明（没有条目的图渲染成空状态）。
    charts: std::collections::HashMap<&'static str, ChartData>,
}

impl ChartsPage {
    pub fn new(
        service: Arc<HrService>,
        hub: &Entity<DataHub>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        // 期间默认取库里最早、最晚的工资月份；一个工资月份都没有时年月栏留空
        let span = service.pay_month_span();
        let from_input = cx.new(|cx| {
            let mut input = InputState::new(window, cx);
            if let Some((from, _)) = span {
                input = input.default_value(from.display());
            }
            input
        });
        let from = cx.new(|_| support::MonthFieldState::wrap(from_input));
        let from_input = from.read(cx).input().clone();
        let to_input = cx.new(|cx| {
            let mut input = InputState::new(window, cx);
            if let Some((_, to)) = span {
                input = input.default_value(to.display());
            }
            input
        });
        let to = cx.new(|_| support::MonthFieldState::wrap(to_input));
        let to_input = to.read(cx).input().clone();

        // 年月改了就重算（只认内容改动：光标移进移出不用重算）
        for input in [from_input, to_input] {
            cx.subscribe_in(&input, window, |this, _, event: &InputEvent, _, cx| {
                if support::content_changed(event) {
                    this.recompute(cx);
                }
            })
            .detach();
        }

        // 组织范围下拉：第一项"全部部门"，后面是全部部门（带层级缩进）
        let options = service.department_options();
        let departments: Vec<(DepartmentId, String)> = options
            .iter()
            .map(|option| (option.id, option.label.clone()))
            .collect();
        let labels = std::iter::once(ALL_DEPARTMENTS.to_string())
            .chain(departments.iter().map(|(_, label)| label.clone()))
            .collect();
        let department = cx.new(|cx| support::searchable_select(labels, Some(0), window, cx));
        cx.subscribe_in(
            &department,
            window,
            |this, _, _: &SelectEvent<SearchableNames>, _, cx| this.recompute(cx),
        )
        .detach();

        // 人员范围：默认"在职"
        let scope = Choice::new(
            &[
                (SCOPE_ON_DUTY.to_string(), "在职".to_string()),
                (SCOPE_ALL.to_string(), "全部（含离职、退休等）".to_string()),
            ],
            Some(SCOPE_ON_DUTY),
            window,
            cx,
        );
        cx.subscribe_in(
            scope.entity(),
            window,
            |this, _, _: &SelectEvent<Vec<String>>, _, cx| this.recompute(cx),
        )
        .detach();

        // 别的页面改了数据：人员统计和工资事实都重取
        let observed = hub.clone();
        cx.observe_in(&observed, window, |this, _, window, cx| {
            this.reload(window, cx)
        })
        .detach();

        let mut page = Self {
            service,
            hub: hub.clone(),
            nav: Navigator::default(),
            from,
            to,
            department,
            departments,
            closed_only: false,
            scope,
            facts: None,
            facts_span: None,
            has_pay_months: span.is_some(),
            person_rows: Arc::new(Vec::new()),
            filter: ReportFilter::default(),
            scope_all: false,
            problem: None,
            summary: String::new(),
            charts: std::collections::HashMap::new(),
        };
        page.reload(window, cx);
        page
    }

    /// 外壳建好之后登记跳转通道。
    pub fn connect_shell(&mut self, bridge: Bridge) {
        self.nav.connect(bridge);
    }

    // ---------- 给界面测试的读取方法 ----------

    /// 某张图说明行的文字；这张图此刻没画（空状态）时是 `None`。
    pub fn caption(&self, chart_id: &str) -> Option<String> {
        self.charts.get(chart_id).map(|chart| chart.caption.clone())
    }

    /// 这张图此刻有没有数据（有数据才会画图表容器）。
    pub fn has_chart(&self, chart_id: &str) -> bool {
        self.charts.contains_key(chart_id)
    }

    /// 上次重算用的筛选条件。
    pub fn filter(&self) -> ReportFilter {
        self.filter.clone()
    }

    /// 人员范围此刻是不是"全部（含离职、退休等）"。
    pub fn scope_all(&self) -> bool {
        self.scope_all
    }

    /// 现在的问题（起始晚于结束、取数失败）；没有时是 `None`。
    pub fn problem(&self) -> Option<&str> {
        self.problem.as_deref()
    }

    /// 筛选卡片下面的期间说明。
    pub fn summary_text(&self) -> &str {
        &self.summary
    }

    // ---------- 取数与重算 ----------

    /// 数据被别的页面改过：人员统计、部门清单、工资事实全部重取。
    fn reload(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.person_rows = Arc::new(self.service.person_stats().unwrap_or_default());
        let options = self.service.department_options();
        self.departments = options
            .iter()
            .map(|option| (option.id, option.label.clone()))
            .collect();
        // 部门下拉整批换选项（机构变过时）。换选项不发 Confirm 事件，尽量停在原来的选择上
        let labels: Vec<String> = std::iter::once(ALL_DEPARTMENTS.to_string())
            .chain(self.departments.iter().map(|(_, label)| label.clone()))
            .collect();
        let selected = self
            .department
            .read(cx)
            .selected_index(cx)
            .map(|index| index.row)
            .unwrap_or(0);
        let selected = selected.min(self.departments.len());
        self.department.update(cx, |select, cx| {
            select.set_items(SearchableNames::new(labels), window, cx);
            select.set_selected_index(Some(IndexPath::new(selected)), window, cx);
        });
        // 工资数据可能变过：把缓存作废，recompute 里按现在的期间重取
        self.facts = None;
        self.facts_span = None;
        self.has_pay_months = self.service.pay_month_span().is_some();
        self.recompute(cx);
    }

    /// 筛选或数据变了之后重算全部图表（同步取数，数据量小）。界面测试也直接调它。
    pub fn recompute(&mut self, cx: &mut Context<Self>) {
        // 期间：两个年月都认得出来才采用；没填完整时保留上一次的结果（任务书口径）
        let from = month_of(&self.from, cx);
        let to = month_of(&self.to, cx);
        let mut problem = None;
        if let (Some(from), Some(to)) = (from, to) {
            if from > to {
                problem = Some(PERIOD_ERROR.to_string());
            } else {
                self.filter.from = Some(from);
                self.filter.to = Some(to);
                // 事实缓存：只有起止月份变了才重取（pay_facts 每次都对编辑中的月份现算）
                if self.facts_span != Some((from, to)) {
                    match self.service.pay_facts(from, to) {
                        Ok(facts) => {
                            self.facts_span = Some((from, to));
                            self.facts = Some(Arc::new(facts));
                        }
                        Err(error) => {
                            self.facts = None;
                            self.facts_span = None;
                            problem = Some(format!("工资数据读取失败：{error}"));
                        }
                    }
                }
            }
        }
        self.problem = problem;
        self.scope_all = self.scope.code(cx).as_deref() == Some(SCOPE_ALL);
        self.filter.closed_only = self.closed_only;
        self.filter.department_ids = self.picked_departments(cx);

        self.charts.clear();
        self.build_headcount_charts();
        if self.problem.is_none() {
            // Arc 克隆一份再借：build_* 里要往 self.charts 写，不能同时借 self.facts
            let facts = self.facts.clone();
            if let Some(facts) = facts.as_deref() {
                self.build_pay_charts(facts);
                self.build_social_charts(facts);
            }
        }
        self.summary = self.build_summary(cx);
        cx.notify();
    }

    /// 组织范围此刻选中的部门集合（含下级，调用方展开好的口径）；"全部部门"（或没选）时是 `None`。
    fn picked_departments(&self, cx: &App) -> Option<HashSet<DepartmentId>> {
        let row = self.department.read(cx).selected_index(cx)?.row;
        if row == 0 {
            return None;
        }
        let (id, _) = self.departments.get(row.checked_sub(1)?)?;
        Some(self.service.expand_department(*id).into_iter().collect())
    }

    /// 筛选卡片下面的期间说明：期间、是否含编辑中的月份、组织范围。
    fn build_summary(&self, cx: &App) -> String {
        if let Some(problem) = &self.problem {
            return problem.clone();
        }
        // 一个工资月份都没有：不提期间，直接说还没有工资表
        if !self.has_pay_months {
            return "还没有工资表，先到「工资」里生成工资表，这里才有得画。".to_string();
        }
        let mut text = match (self.filter.from, self.filter.to) {
            (Some(from), Some(to)) => format!("{} 至 {}", from.display(), to.display()),
            _ => "期间未填完整，先按上一次的结果显示".to_string(),
        };
        let has_open_month = self
            .facts
            .as_deref()
            .is_some_and(|facts| facts.iter().any(|fact| !fact.closed));
        if !self.filter.closed_only && has_open_month {
            text.push_str("，含编辑中的月份");
        }
        if let Some(label) = self.picked_department_label(cx) {
            text.push_str(&format!("，组织范围：{label}"));
        }
        text
    }

    /// 组织范围选中的部门显示文字；"全部部门"时是 `None`。
    fn picked_department_label(&self, cx: &App) -> Option<&str> {
        let row = self.department.read(cx).selected_index(cx)?.row;
        if row == 0 {
            return None;
        }
        self.departments
            .get(row.checked_sub(1)?)
            .map(|(_, label)| label.as_str())
    }

    // ---------- 图表数据 ----------

    /// 人员结构那组：只受"人员范围"影响，与期间、组织范围无关。
    fn build_headcount_charts(&mut self) {
        self.put_count_chart("chart-department-headcount", HeadcountDimension::Department);
        self.put_count_chart("chart-category-pie", HeadcountDimension::Category);
        self.put_count_chart("chart-age-bands", HeadcountDimension::AgeBand);
        self.put_count_chart("chart-gender-pie", HeadcountDimension::Gender);
        self.put_count_chart("chart-education", HeadcountDimension::Education);
        self.put_count_chart("chart-status", HeadcountDimension::Status);
    }

    /// 一张人数图：`count_by` 分桶，说明行给"共 N 人"；合计为 0 就不放（渲染成空状态）。
    fn put_count_chart(&mut self, id: &'static str, dimension: HeadcountDimension) {
        // 在职状态编码筛"在职"范围；"全部"时数所有未作废的人
        let statuses: Option<Vec<String>> = if self.scope_all {
            None
        } else {
            Some(vec![status::ON_DUTY.to_string()])
        };
        let buckets = count_by(&self.person_rows, dimension, statuses.as_deref());
        let total: u32 = buckets.iter().map(|bucket| bucket.count).sum();
        // 年龄段的空档也返回（横轴不跳格），所以一个都没数进来时桶不是空的、合计是 0——
        // 合计为 0 就当成没有数据（渲染成空状态），不画一排 0 高的空柱
        if total == 0 {
            return;
        }
        let points = buckets
            .into_iter()
            .map(|bucket| (bucket.label, i64::from(bucket.count)))
            .collect();
        self.charts.insert(
            id,
            ChartData {
                points,
                caption: format!("共 {total} 人"),
            },
        );
    }

    /// 工资那组：逐月四张 + 按部门两张。
    fn build_pay_charts(&mut self, facts: &[MonthFacts]) {
        self.put_monthly_chart(facts, "chart-monthly-gross", ReportMeasure::Gross);
        self.put_monthly_chart(facts, "chart-monthly-net", ReportMeasure::Net);
        self.put_monthly_chart(facts, "chart-monthly-tax", ReportMeasure::Tax);
        self.put_monthly_chart(facts, "chart-monthly-cost", ReportMeasure::Cost);
        self.put_department_chart(facts, "chart-department-net", col::NET);
        self.put_department_chart(facts, "chart-department-gross-pie", col::GROSS);
    }

    /// 社保公积金那组：逐月两张 + 按险种两张 + 按部门一张。
    ///
    /// 刻意把两种"个人社保"分开画：逐月个人缴纳用工资表的"代扣代缴合计"口径
    /// （`by_month(SocialPerson)`，只有计发行有数），按险种构成用参保口径
    /// （`social_by_kind(Person)`，不计发但参保的人也有数）——有借调、待岗的人时两者不相等。
    fn build_social_charts(&mut self, facts: &[MonthFacts]) {
        self.put_monthly_chart(
            facts,
            "chart-monthly-social-unit",
            ReportMeasure::SocialUnit,
        );
        self.put_monthly_chart(
            facts,
            "chart-monthly-social-person",
            ReportMeasure::SocialPerson,
        );
        if let Ok(kinds) = social_by_kind(facts, &self.filter, SocialSide::Unit) {
            let points = kinds
                .into_iter()
                .map(|(_, name, cents)| (name, cents))
                .collect();
            self.put_money_chart("chart-social-unit-by-kind", points);
        }
        if let Ok(kinds) = social_by_kind(facts, &self.filter, SocialSide::Person) {
            let points = kinds
                .into_iter()
                .map(|(_, name, cents)| (name, cents))
                .collect();
            self.put_money_chart("chart-social-person-by-kind", points);
        }
        self.put_department_chart(facts, "chart-department-social-unit", col::SOCIAL_UNIT);
    }

    /// 一张分月图：`by_month` 的"全体"一行，跳过整月没有工资表的月份
    /// （那种月份的格子是空格不是 0，画成 0 会把"没表"说成"当月为 0"，误导人）。
    fn put_monthly_chart(
        &mut self,
        facts: &[MonthFacts],
        id: &'static str,
        measure: ReportMeasure,
    ) {
        let Ok(table) = by_month(facts, ReportDimension::All, measure, &self.filter) else {
            return;
        };
        let Some(row) = table.rows.iter().find(|row| !row.is_total) else {
            return;
        };
        // 列：第 0 列是维度值，最后是"合计"，中间是各月（列编码就是 2026-08 这样的月份文字）
        let mut points = Vec::new();
        for (index, column) in table.columns.iter().enumerate().skip(1) {
            if column.key == col::TOTAL {
                continue;
            }
            if let Some(ReportCell::Money(cents)) = row.cells.get(index) {
                points.push((column.key.clone(), *cents));
            }
        }
        self.put_money_chart(id, points);
    }

    /// 一张按部门的图（柱状或饼）：`summarize` 的部门各行（排除合计行），取指定金额列。
    fn put_department_chart(&mut self, facts: &[MonthFacts], id: &'static str, column_key: &str) {
        let Ok(table) = summarize(facts, ReportDimension::Department, &self.filter) else {
            return;
        };
        let Some((index, _)) = table
            .columns
            .iter()
            .enumerate()
            .find(|(_, column)| column.key == column_key)
        else {
            return;
        };
        let points = table
            .rows
            .iter()
            .filter(|row| !row.is_total)
            .filter_map(|row| match row.cells.get(index) {
                Some(ReportCell::Money(cents)) => Some((row.label.clone(), *cents)),
                _ => None,
            })
            .collect();
        self.put_money_chart(id, points);
    }

    /// 一张金额图：有数据才放；说明行给合计。合计相加溢出时宁可不画
    /// （领域层汇总早已对溢出报错，正常到不了这里）。
    fn put_money_chart(&mut self, id: &'static str, points: Vec<(String, i64)>) {
        if points.is_empty() {
            return;
        }
        let total = points
            .iter()
            .try_fold(0_i64, |sum, (_, cents)| sum.checked_add(*cents));
        let Some(total) = total else {
            return;
        };
        let caption = format!("合计 {} 元", format_cents(total));
        self.charts.insert(id, ChartData { points, caption });
    }

    /// 这张图没数据时的空状态文字。
    fn empty_text(&self, group: Group) -> String {
        match group {
            Group::Headcount => {
                if self.person_rows.is_empty() {
                    "还没有员工档案，先到「人员信息 › 员工档案」登记。".to_string()
                } else {
                    "这部分没有数据。".to_string()
                }
            }
            Group::Pay | Group::Social => {
                if self.problem.is_some() {
                    PERIOD_ERROR.to_string()
                } else if self.facts.is_some() {
                    "当前筛选范围内没有工资数据。".to_string()
                } else {
                    "还没有工资表。".to_string()
                }
            }
        }
    }
}

/// 年月栏此刻的值；写得认不出来时是 `None`（保留上一次的结果）。
fn month_of(state: &Entity<support::MonthFieldState>, cx: &App) -> Option<YearMonth> {
    let raw = state.read(cx).input().read(cx).value().trim().to_string();
    YearMonth::parse(&raw)
}
