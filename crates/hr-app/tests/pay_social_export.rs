//! 工作包 S5 的验收：社保缴费明细表导出（`hr_app::pay::export::export_social_detail`、
//! `export_file_names`；二期第 2 步开发方案 1.4.6、交付分册 1.8）。
//!
//! 真的开一个数据文件、真的走 `HrService` 上的用例：参保、基数、参数、欠款都走服务层；员工档案、部门、
//! 薪酬标准用 `hr-storage` 的仓储函数直接写进同一个数据文件（编造的数据）。导出的工作簿用 `calamine` 读回，
//! 每人每险种逐格和领域层纯函数现算的期望值比：读回来的是浮点数，按"四舍五入到分"比较，不比较浮点本身
//! （交付分册 1.8 第 3 条）。
//!
//! 人名、工号、身份证号全部编造（"测试甲"……、不存在的地址码 `000000`）；金额都是说明用的数，期望值写成
//! `yuan("…")` 这样的以元为单位的形式，由领域层的 `money::parse_cents` 换成整数"分"（不用浮点）。每个测试用自己的
//! 临时目录（系统临时目录下带进程号的本项目专属目录），测完清理；导出的文件也写在这个临时目录里。

use std::cell::Cell;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use calamine::{Data, Reader, open_workbook_auto};
use hr_app::{AppError, HrService};
use hr_domain::mask::MaskRules;
use hr_domain::model::codes;
use hr_domain::model::{
    AuditEntry, Department, DepartmentId, Employee, EmployeeId, EmployeeInput, ItemStatus, Unit,
    UnitId,
};
use hr_domain::money::parse_cents;
use hr_domain::pay_model::codes::pay_item;
use hr_domain::pay_model::{
    EnrollStatus, PayMethod, PayMonth, Rounding, SalaryStandard, SalaryStandardId, SocialBase,
    SocialBaseId, SocialEnrollment, SocialEnrollmentId, SocialKind, StandardSource,
};
use hr_domain::pay_rule::{self, keys};
use hr_domain::social::{self, SocialParams};
use hr_storage::repo;
use rusqlite::Connection;
use rust_decimal::Decimal;

/// 服务层的操作人（预置、日志里记的名字）。
const BY: &str = "测试用户";
/// 直接写库时用的时间。
const AT: &str = "2027-03-01 09:00:00";
/// 测试里的工资月份；计划发放日期在次月 10 日。
const MONTH: &str = "2027-01";
const PAY_DATE: &str = "2027-02-10";
/// 工作表的名字。
const SHEET_DETAIL: &str = "社保缴费明细";
/// 17 列表头（和 `social_columns` 的清单一致；列的取舍等使用者看过样表再调——方案 0.2 第 14 条）。
const HEADERS: [&str; 17] = [
    "工资月份",
    "工号",
    "姓名",
    "部门",
    "身份证号",
    "险种名称",
    "参保状态",
    "缴费基数",
    "截断后基数",
    "单位比例",
    "单位部分",
    "个人比例",
    "个人部分",
    "大病固定加项",
    "本月垫付",
    "累计未还余额",
    "备注",
];
/// 各列的下标（按 [`HEADERS`] 的顺序）。
const COLUMN_EMPLOYEE_NO: usize = 1;
const COLUMN_DEPARTMENT: usize = 3;
const COLUMN_ID_NUMBER: usize = 4;
const COLUMN_KIND: usize = 5;
const COLUMN_STATUS: usize = 6;
const COLUMN_BASE: usize = 7;
const COLUMN_CLAMPED: usize = 8;
const COLUMN_UNIT_RATE: usize = 9;
const COLUMN_UNIT_AMOUNT: usize = 10;
const COLUMN_PERSON_RATE: usize = 11;
const COLUMN_PERSON_AMOUNT: usize = 12;
const COLUMN_ILLNESS: usize = 13;
const COLUMN_CHARGED: usize = 14;
const COLUMN_BALANCE: usize = 15;
const COLUMN_NOTE: usize = 16;
/// 参保状态是"其他单位缴"时"单位部分"一格的文字。
const OTHER_UNIT_LABEL: &str = "其他单位缴";
/// 导出完整值时日志摘要后面带的一句（同一期名册、工资表导出）。
const REVEALED_NOTE: &str = "，含敏感信息的完整值";

// ---------- 读回 ----------

/// 读回的一格。
#[derive(Debug, PartialEq)]
enum Value {
    Empty,
    Text(String),
    Number(f64),
}

/// 读回的一张工作表：第 0 行就是 Excel 的第 1 行。
#[derive(Debug, PartialEq)]
struct Sheet {
    name: String,
    rows: Vec<Vec<Value>>,
}

impl Sheet {
    /// 某一格（行、列都从 0 起）；表里没有这一格当作空格子。
    fn cell(&self, row: usize, column: usize) -> &Value {
        static EMPTY: Value = Value::Empty;
        self.rows
            .get(row)
            .and_then(|row| row.get(column))
            .unwrap_or(&EMPTY)
    }

    /// 第 1 行的文字，按列。
    fn header(&self) -> Vec<String> {
        self.rows[0]
            .iter()
            .map(|cell| match cell {
                Value::Text(text) => text.clone(),
                Value::Empty => String::new(),
                other => panic!("表头里出现了不是文字的格：{other:?}"),
            })
            .collect()
    }
}

/// 读回一格：导出的工作簿里只该有空格子、文字和数值。
fn value_of(data: &Data) -> Value {
    match data {
        Data::Empty => Value::Empty,
        Data::String(text) => Value::Text(text.clone()),
        Data::Float(number) => Value::Number(*number),
        Data::Int(number) => Value::Number(*number as f64),
        other => panic!("导出的工作簿里不该有这种格：{other:?}"),
    }
}

/// 用 `calamine` 读回导出的工作簿，按工作表的顺序。
fn read(path: &Path) -> Vec<Sheet> {
    let mut book = open_workbook_auto(path).expect("打开导出的工作簿");
    book.sheet_names()
        .into_iter()
        .map(|name| {
            let range = book.worksheet_range(&name).expect("读工作表");
            Sheet {
                name,
                rows: range
                    .rows()
                    .map(|row| row.iter().map(value_of).collect())
                    .collect(),
            }
        })
        .collect()
}

/// 一格金额读回来是多少"分"：浮点按"四舍五入到分"取整（交付分册 1.8 第 3 条）。
fn cents_of(value: &Value) -> i64 {
    let Value::Number(number) = value else {
        panic!("应当是数值格，实际是 {value:?}")
    };
    (number * 100.0).round() as i64
}

/// 一格里应当是什么。
#[derive(Debug, PartialEq)]
enum Money {
    Empty,
    Text(String),
    Cents(i64),
}

fn text(text: &str) -> Money {
    if text.is_empty() {
        Money::Empty
    } else {
        Money::Text(text.to_string())
    }
}

/// 比例格的期望：百分数文字（16%、0.3%、0%）；还没设置（`None`）是空格子、不写 0。
fn percent(rate: Option<Decimal>) -> Money {
    match rate {
        Some(rate) => Money::Text(format!("{}%", (rate * Decimal::from(100)).normalize())),
        None => Money::Empty,
    }
}

fn assert_cell(context: String, cell: &Value, expected: &Money) {
    match (cell, expected) {
        (Value::Empty, Money::Empty) => {}
        (Value::Text(got), Money::Text(want)) => assert_eq!(got, want, "{context}"),
        (Value::Number(number), Money::Cents(cents)) => assert_eq!(
            (number * 100.0).round() as i64,
            *cents,
            "{context}：读回来的是 {number}"
        ),
        (cell, expected) => panic!("{context}：格子里是 {cell:?}，应当是 {expected:?}"),
    }
}

/// 找某个工号某个险种的那一行（数据从第 2 行起）；合计行的工号是空的，不会被找到。
fn row_of(sheet: &Sheet, employee_no: &str, kind: SocialKind) -> usize {
    for (index, row) in sheet.rows.iter().enumerate().skip(1) {
        let no_matches = matches!(&row[COLUMN_EMPLOYEE_NO], Value::Text(no) if no == employee_no);
        let kind_matches = matches!(&row[COLUMN_KIND], Value::Text(label) if label == kind.label());
        if no_matches && kind_matches {
            return index;
        }
    }
    panic!("找不到 {employee_no} 的「{}」行", kind.label());
}

// ---------- 夹具 ----------

/// 测试专用的临时数据目录，测完整个删掉。
struct TempDir(PathBuf);

impl TempDir {
    fn new(tag: &str) -> Self {
        let dir = std::env::temp_dir().join(format!(
            "hr_sys_app_pay_social_export_{tag}_{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        Self(dir)
    }

    fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// 一个打开着的服务和它的数据目录。测试数据直接写进同一个数据文件，用例走服务层。
// 字段按这个顺序声明：Rust 按声明顺序释放字段，服务（连同它打开的连接）先关掉，临时目录才删得掉（Windows 上文件被占用着删不了）。
struct Fixture {
    service: Arc<HrService>,
    /// 编造身份证号的流水号：同一个夹具里从 1 起。
    id_sequence: Cell<u32>,
    _dir: TempDir,
}

impl Fixture {
    /// 用服务打开（第一次打开会预置字典、工资项目），操作人是 [`BY`]。
    fn new(tag: &str) -> Self {
        let dir = TempDir::new(tag);
        let (service, _) = HrService::open(dir.path(), BY).expect("打开数据文件");
        Self {
            service,
            id_sequence: Cell::new(1),
            _dir: dir,
        }
    }

    /// 另开一个到同一个数据文件的连接，交给仓储函数写测试数据或读库核对；用完就关掉。
    fn raw<T>(&self, work: impl FnOnce(&Connection) -> T) -> T {
        let conn = Connection::open(self.service.database_path()).expect("直接打开数据文件");
        conn.pragma_update(None, "foreign_keys", "ON")
            .expect("打开外键检查");
        work(&conn)
    }

    /// 导出的文件放在临时目录里。
    fn out(&self, file_name: &str) -> PathBuf {
        self._dir.path().join(file_name)
    }

    /// 两个部门（同一个测试单位）："乙部"排在"甲部"前面。返回（甲部编号，乙部编号）。
    fn departments(&self) -> (DepartmentId, DepartmentId) {
        self.raw(|conn| {
            let mut unit = Unit {
                id: UnitId(0),
                code: "TST".to_string(),
                name: "测试单位（编造）".to_string(),
                short_name: "测试".to_string(),
                sort_order: 1,
                status: ItemStatus::Active,
            };
            repo::org::insert_unit(conn, &mut unit, AT, BY).expect("写单位");
            let make = |code: &str, name: &str, sort_order| Department {
                id: DepartmentId(0),
                unit_id: unit.id,
                parent_id: None,
                code: code.to_string(),
                name: name.to_string(),
                sort_order,
                status: ItemStatus::Active,
            };
            let mut second = make("B", "测试乙部", 1);
            repo::org::insert_department(conn, &mut second, AT, BY).expect("写部门");
            let mut first = make("A", "测试甲部", 2);
            repo::org::insert_department(conn, &mut first, AT, BY).expect("写部门");
            (first.id, second.id)
        })
    }

    /// 登记一个在岗的人，身份证号是不存在的地址码开头的 18 位编造号。
    fn on_duty_in(&self, employee_no: &str, name: &str, department: DepartmentId) -> EmployeeId {
        let sequence = self.id_sequence.get();
        self.id_sequence.set(sequence + 1);
        self.raw(|conn| {
            let entry = day("2015-07-01");
            let input = EmployeeInput {
                employee_no: employee_no.to_string(),
                name: name.to_string(),
                id_number: format!("00000019850301{sequence:04}"),
                company_entry_date: Some(entry),
                first_entry_date: Some(entry),
                employment_status: codes::status::ON_DUTY.to_string(),
                department_id: Some(department),
                ..EmployeeInput::default()
            };
            let mut employee = Employee::new(input);
            repo::employee::insert_employee(conn, &mut employee, AT, BY).expect("写员工");
            employee.id
        })
    }

    /// 登记一个按固定月金额发的内退人员（编造信息），身份证号是另一种生日的编造号。
    fn early_retired_in(
        &self,
        employee_no: &str,
        name: &str,
        department: DepartmentId,
    ) -> EmployeeId {
        let sequence = self.id_sequence.get();
        self.id_sequence.set(sequence + 1);
        self.raw(|conn| {
            let entry = day("2010-03-01");
            let input = EmployeeInput {
                employee_no: employee_no.to_string(),
                name: name.to_string(),
                id_number: format!("00000019620901{sequence:04}"),
                company_entry_date: Some(entry),
                first_entry_date: Some(entry),
                employment_status: codes::status::EARLY_RETIRED.to_string(),
                department_id: Some(department),
                ..EmployeeInput::default()
            };
            let mut employee = Employee::new(input);
            repo::employee::insert_employee(conn, &mut employee, AT, BY).expect("写员工");
            employee.id
        })
    }

    /// 这个人档案上的身份证号（完整值）。
    fn full_id_number(&self, employee: EmployeeId) -> String {
        self.raw(|conn| {
            repo::employee::employee(conn, employee)
                .expect("读员工")
                .expect("有这个人")
                .input
                .id_number
        })
    }

    /// 登记一段薪酬标准，从 `from` 起一直有效；发法和金额以元为单位给。
    fn standard(
        &self,
        employee: EmployeeId,
        method: PayMethod,
        from: &str,
        amount: &str,
    ) -> SalaryStandardId {
        self.raw(|conn| {
            let mut standard = SalaryStandard {
                id: SalaryStandardId(0),
                employee_id: employee,
                method,
                effective_from: hr_domain::dates::YearMonth::parse(from).expect("测试年月有效"),
                effective_to: None,
                amount_cents: yuan(amount),
                source: StandardSource::Manual,
                note: String::new(),
                voided: false,
            };
            repo::pay::insert_salary_standard(conn, &mut standard, AT, BY).expect("写薪酬标准");
            standard.id
        })
    }

    /// 把公积金的缴存比例改成本测试要用的 5%（参考值里这一栏是**留空**的——5%～12% 自主申报，
    /// 本单位值由使用者录；补扣要把实发压成负数，得有它）。同键同生效月只能有一条，这里改种子的那一条的值。
    fn seed_hpf_rate(&self) {
        self.raw(|conn| {
            let mut rule = repo::pay::pay_rules(conn)
                .expect("读参数")
                .into_iter()
                .find(|rule| rule.rule_key == keys::RATE_HPF && !rule.voided)
                .expect("种子里有公积金比例那一版");
            rule.value_text = r#"{"rate":"0.05"}"#.to_string();
            repo::pay::update_pay_rule(conn, &rule, AT, BY).expect("改公积金缴存比例");
        });
    }

    /// 把计算要用的参数按参考值各登一版（没有参考值的不登）；`with_social` 为假时不登 `social.*` 的键
    /// （社保参数没设置齐的库）。
    fn seed_rules(&self, with_social: bool) {
        self.raw(|conn| {
            for spec in pay_rule::RULES {
                if !with_social && spec.key.starts_with(keys::SOCIAL_PREFIX) {
                    continue;
                }
                if let Some(value) = pay_rule::default_value(spec.key) {
                    let mut rule = hr_domain::pay_model::PayRule {
                        id: hr_domain::pay_model::PayRuleId(0),
                        rule_key: spec.key.to_string(),
                        effective_from: hr_domain::dates::YearMonth::parse("2026-01")
                            .expect("测试年月有效"),
                        value_text: value.to_string(),
                        note: String::new(),
                        voided: false,
                    };
                    repo::pay::insert_pay_rule(conn, &mut rule, AT, BY).expect("写参数");
                }
            }
        })
    }

    /// 登记一段参保信息（从 `from` 起到 `to` 或一直有效），说明照原文写进去。
    fn enroll(
        &self,
        employee: EmployeeId,
        kind: SocialKind,
        status: EnrollStatus,
        from: &str,
        to: Option<&str>,
        note: &str,
    ) {
        let mut row = SocialEnrollment {
            id: SocialEnrollmentId(0),
            employee_id: employee,
            kind,
            status,
            start_month: hr_domain::dates::YearMonth::parse(from).expect("测试年月有效"),
            end_month: to
                .map(|month| hr_domain::dates::YearMonth::parse(month).expect("测试年月有效")),
            note: note.to_string(),
            voided: false,
        };
        self.service
            .save_enrollment(&mut row)
            .expect("登记参保信息");
    }

    /// 登记一段缴费基数（从 `from` 起到 `to` 或一直有效）；金额以元为单位给。
    fn base(
        &self,
        employee: EmployeeId,
        kind: SocialKind,
        from: &str,
        to: Option<&str>,
        amount: &str,
    ) {
        let mut row = SocialBase {
            id: SocialBaseId(0),
            employee_id: employee,
            kind,
            base_cents: yuan(amount),
            start_month: hr_domain::dates::YearMonth::parse(from).expect("测试年月有效"),
            end_month: to
                .map(|month| hr_domain::dates::YearMonth::parse(month).expect("测试年月有效")),
            note: String::new(),
            voided: false,
        };
        self.service
            .save_social_base(&mut row)
            .expect("登记缴费基数");
    }

    /// 六个险种全部"本单位缴"的参保信息（从 2026-01 起一直有效）。
    fn enroll_all_own(&self, employee: EmployeeId) {
        for kind in SocialKind::ALL {
            self.enroll(employee, kind, EnrollStatus::Own, "2026-01", None, "");
        }
    }

    /// 新建 [`MONTH`] 这个月份；税款所属期由服务层按计划发放日期带出。
    fn create(&self) {
        self.service
            .create_period(pay(MONTH), day(PAY_DATE), None)
            .expect("新建工资月份");
    }

    /// 某个工资项目。
    fn item(&self, code: &str) -> hr_domain::pay_model::PayItem {
        self.service
            .pay_items()
            .expect("读工资项目")
            .into_iter()
            .find(|item| item.code == code)
            .unwrap_or_else(|| panic!("没有工资项目 {code}"))
    }

    /// 操作日志里某种操作、某类对象的记录，新的在前。
    fn audit(&self, action: &str, entity_type: &str) -> Vec<AuditEntry> {
        self.raw(|conn| {
            repo::system::audit_log(conn, None, 1000)
                .expect("读操作日志")
                .into_iter()
                .filter(|entry| entry.action == action && entry.entity_type == entity_type)
                .collect()
        })
    }

    /// 导出缴费明细的操作日志，新的在前。
    fn export_logs(&self) -> Vec<AuditEntry> {
        self.audit("export", "pay_period")
    }

    /// 操作日志的总条数。
    fn audit_count(&self) -> usize {
        self.raw(|conn| {
            repo::system::audit_log(conn, None, 100_000)
                .expect("读操作日志")
                .len()
        })
    }

    /// 以掩码导出一次到临时目录，读回工作簿；顺带核对返回的路径补上了 `.xlsx`。
    fn export(
        &self,
        month: &str,
        file_name: &str,
        reveal_sensitive: bool,
    ) -> (PathBuf, Vec<Sheet>) {
        let path = self.out(file_name);
        let result = self
            .service
            .export_social_detail(pay(month), &path, reveal_sensitive)
            .expect("导出缴费明细");
        assert_eq!(result.path, self.out(&format!("{file_name}.xlsx")));
        assert_eq!(result.reveal_sensitive, reveal_sensitive);
        let written = result.path;
        assert!(written.is_file(), "文件真的写出来了");
        (written.clone(), read(&written))
    }
}

// ---------- 期望值的算法（领域层纯函数现算，和导出同一套输入） ----------

/// 参考值整套装成 [`SocialParams`]（"按现行政策填入"填的就是它们）。
fn params() -> SocialParams {
    let default = |key: &'static str| -> &'static str {
        pay_rule::default_value(key).expect("社保键有参考值")
    };
    let mut rates = BTreeMap::new();
    for (key, kind) in [
        (keys::RATE_PENSION, SocialKind::Pension),
        (keys::RATE_MEDICAL, SocialKind::Medical),
        (keys::RATE_UNEMPLOYMENT, SocialKind::Unemployment),
        (keys::RATE_MATERNITY, SocialKind::Maternity),
        (keys::RATE_INJURY, SocialKind::Injury),
        (keys::RATE_HPF, SocialKind::Hpf),
    ] {
        let rates_of = social::parse_social_rates(key, default(key), kind).expect("参考值合法");
        rates.insert(kind.as_str().to_string(), rates_of);
    }
    SocialParams {
        rates,
        insurance_bounds: social::parse_social_bounds(
            keys::BASE_BOUNDS,
            default(keys::BASE_BOUNDS),
        )
        .expect("参考值合法"),
        hpf_bounds: social::parse_social_hpf_bounds(keys::HPF_BOUNDS, default(keys::HPF_BOUNDS))
            .expect("参考值合法"),
        hpf_district: social::parse_hpf_district(keys::HPF_DISTRICT, default(keys::HPF_DISTRICT))
            .expect("参考值合法"),
        critical_illness: social::parse_critical_illness(
            keys::CRITICAL_ILLNESS,
            default(keys::CRITICAL_ILLNESS),
        )
        .expect("参考值合法"),
    }
}

/// 险种个人部分按哪个项目的取整方式取整（预置项目直接按编码找；生育、工伤没有个人槽）。
fn rounding_of(f: &Fixture, kind: SocialKind) -> Rounding {
    let code = match kind {
        SocialKind::Pension => pay_item::SOCIAL_PENSION,
        SocialKind::Unemployment => pay_item::SOCIAL_UNEMPLOYMENT,
        SocialKind::Medical => pay_item::SOCIAL_MEDICAL,
        SocialKind::Hpf => pay_item::SOCIAL_HPF,
        SocialKind::Maternity | SocialKind::Injury => return Rounding::Cent,
    };
    f.item(code).rounding
}

/// 一个人一个险种的期望行（金额之外的那些格子直接给）。
struct ExpectedRow {
    /// 截断后的基数（登记基数给了才有）。
    clamped: Option<i64>,
    unit_rate: Money,
    unit: Money,
    person_rate: Money,
    person: Money,
    illness: Money,
}

/// 一个人一个险种的期望值：领域层纯函数现算，和导出同一套输入（方案 1.4.6 的口径）。
fn expected_row(
    kind: SocialKind,
    status: EnrollStatus,
    base_cents: Option<i64>,
    params: &SocialParams,
    rounding: Rounding,
) -> ExpectedRow {
    let bounds = social::bounds_of(params, kind);
    let rates = params.rates.get(kind.as_str()).expect("六个险种的费率都在");
    let own = status == EnrollStatus::Own;
    // 单位部分：截断 → 精确乘 → 到分四舍五入；医疗那一行带大病的单位固定金额
    let unit = if !own {
        Money::Text(OTHER_UNIT_LABEL.to_string())
    } else {
        match (rates.unit, base_cents) {
            (Some(rate), Some(base)) => {
                let mut cents =
                    social::unit_contribution(base, &bounds, rate).expect("单位部分算得出");
                if kind == SocialKind::Medical {
                    cents += params.critical_illness.unit_cents;
                }
                Money::Cents(cents)
            }
            _ => Money::Empty,
        }
    };
    // 个人部分：截断 → 精确乘 → 按项目的取整方式取整；其他单位缴的留空
    let person = if own {
        match (rates.person, base_cents) {
            (Some(rate), Some(base)) => Money::Cents(
                social::round_product(
                    social::contribution(base, &bounds, rate).expect("个人部分算得出"),
                    rounding,
                )
                .expect("取整方式有效"),
            ),
            _ => Money::Empty,
        }
    } else {
        Money::Empty
    };
    // 大病固定加项（个人）只在医疗那一行带
    let illness = if kind == SocialKind::Medical && own {
        Money::Cents(social::critical_illness_person(params))
    } else {
        Money::Empty
    };
    ExpectedRow {
        clamped: base_cents.map(|base| social::clamp_base(base, &bounds)),
        unit_rate: percent(rates.unit),
        unit,
        person_rate: percent(rates.person),
        person,
        illness,
    }
}

/// 把一个险种的一行和期望逐格比（除工号、姓名、部门、身份证号、本月垫付、累计未还余额之外的全部格子）。
fn assert_amount_cells(
    sheet: &Sheet,
    row: usize,
    employee_no: &str,
    kind: SocialKind,
    base_cents: Option<i64>,
    want: &ExpectedRow,
) {
    let context = |column: usize| {
        format!(
            "{SHEET_DETAIL} 第 {} 行「{}（{employee_no}）」第 {} 列",
            row + 1,
            kind.label(),
            column + 1
        )
    };
    assert_cell(
        context(COLUMN_BASE),
        sheet.cell(row, COLUMN_BASE),
        &base_cents.map_or(Money::Empty, Money::Cents),
    );
    match (&want.clamped, sheet.cell(row, COLUMN_CLAMPED)) {
        (Some(cents), cell) => assert_cell(context(COLUMN_CLAMPED), cell, &Money::Cents(*cents)),
        (None, cell) => assert_cell(context(COLUMN_CLAMPED), cell, &Money::Empty),
    }
    assert_cell(
        context(COLUMN_UNIT_RATE),
        sheet.cell(row, COLUMN_UNIT_RATE),
        &want.unit_rate,
    );
    assert_cell(
        context(COLUMN_UNIT_AMOUNT),
        sheet.cell(row, COLUMN_UNIT_AMOUNT),
        &want.unit,
    );
    assert_cell(
        context(COLUMN_PERSON_RATE),
        sheet.cell(row, COLUMN_PERSON_RATE),
        &want.person_rate,
    );
    assert_cell(
        context(COLUMN_PERSON_AMOUNT),
        sheet.cell(row, COLUMN_PERSON_AMOUNT),
        &want.person,
    );
    assert_cell(
        context(COLUMN_ILLNESS),
        sheet.cell(row, COLUMN_ILLNESS),
        &want.illness,
    );
}

// ---------- 小件 ----------

/// 以元为单位的金额换成整数"分"（`6,000.00` → 600000）。
fn yuan(text: &str) -> i64 {
    parse_cents(text)
        .expect("金额写法有效")
        .expect("不是空金额")
}

fn pay(text: &str) -> PayMonth {
    PayMonth::parse(text).expect("测试工资月份有效")
}

fn day(text: &str) -> hr_domain::civil::Date {
    hr_domain::dates::parse_day(text, "date").expect("测试日期有效")
}

/// 用例被拒时给使用者看的那句话：服务层自己给的一句（`Message`），或者领域层那句原样带出来的（`Domain`）。
fn message_of(error: AppError) -> String {
    match error {
        AppError::Message(text) => text,
        AppError::Domain(error) => error.message,
        other => panic!("应当是给使用者看的一句话，实际是 {other:?}"),
    }
}

// ---------- 场景 ----------

/// 甲（T0001，乙部）、乙（T0002，甲部）两个人，六个险种全部"本单位缴"，各有一套参保信息和基数：
/// 甲的基数 4,000.00（低于下限，按下限 4,403.00 算），乙的 40,000.00（高于上限，按上限 22,017.00 算；
/// 公积金上限 32,543.00）。`annual_standard` 给了就再给两人各登一段年薪制标准（要在建月份**之前**登，
/// 名单按规则带出时口径才一致——要封账的月份用）。
fn scenario_two_own(f: &Fixture, annual_standard: Option<&str>) -> (EmployeeId, EmployeeId) {
    let (first, second) = f.departments();
    f.seed_rules(true);
    let jia = f.on_duty_in("T0001", "测试甲", second);
    let yi = f.on_duty_in("T0002", "测试乙", first);
    f.enroll_all_own(jia);
    f.enroll_all_own(yi);
    for kind in SocialKind::ALL {
        f.base(jia, kind, "2026-01", None, "4,000.00");
        f.base(yi, kind, "2026-01", None, "40,000.00");
    }
    if let Some(amount) = annual_standard {
        f.standard(jia, PayMethod::Annual, "2026-01", amount);
        f.standard(yi, PayMethod::Annual, "2026-01", amount);
    }
    f.create();
    (jia, yi)
}

/// 一行"人"的格子（工号、姓名、部门、身份证号、本月垫付、累计未还余额）和期望比。
/// `person` 是（工号，姓名，部门，身份证号）。
fn assert_person_cells(
    sheet: &Sheet,
    row: usize,
    person: (&str, &str, &str, &str),
    charged: i64,
    balance: i64,
) {
    let (employee_no, name, department, id_number) = person;
    let context = |column: usize| {
        format!(
            "{SHEET_DETAIL} 第 {} 行（{employee_no}）第 {} 列",
            row + 1,
            column + 1
        )
    };
    assert_cell(
        context(COLUMN_EMPLOYEE_NO),
        sheet.cell(row, COLUMN_EMPLOYEE_NO),
        &text(employee_no),
    );
    assert_cell(context(2), sheet.cell(row, 2), &text(name));
    assert_cell(
        context(COLUMN_DEPARTMENT),
        sheet.cell(row, COLUMN_DEPARTMENT),
        &text(department),
    );
    assert_cell(
        context(COLUMN_ID_NUMBER),
        sheet.cell(row, COLUMN_ID_NUMBER),
        &text(id_number),
    );
    assert_cell(
        context(COLUMN_CHARGED),
        sheet.cell(row, COLUMN_CHARGED),
        &Money::Cents(charged),
    );
    assert_cell(
        context(COLUMN_BALANCE),
        sheet.cell(row, COLUMN_BALANCE),
        &Money::Cents(balance),
    );
}

/// 各行金额的和。
fn sum_cents(values: &[i64]) -> i64 {
    values.iter().sum()
}

// ---------- 逐格核对 ----------

/// 第 1 行 17 格、顺序和文字固定，没有标题行；每个人每个险种的每个数和领域层纯函数现算的一致
/// （低于 / 高于上下限的截断、单位部分的四舍五入、大病只在医疗那一行带、公积金按元取整）；
/// 表尾合计行只合计三个"每人每险种"的金额列，人的层面的两列不合计。
#[test]
fn the_workbook_has_17_columns_and_every_cell_matches_the_domain_functions() {
    let f = Fixture::new("cells");
    let (jia, yi) = scenario_two_own(&f, None);
    let reference = params();
    let rules = MaskRules::default();

    let (_, sheets) = f.export(MONTH, "明细", false);
    assert_eq!(sheets.len(), 1, "一张工作簿一张工作表");
    let sheet = &sheets[0];
    assert_eq!(sheet.name, SHEET_DETAIL);
    assert_eq!(
        sheet.header(),
        HEADERS.iter().map(|h| h.to_string()).collect::<Vec<_>>()
    );
    // 表头一行、两人各 6 行、末尾一行合计
    assert_eq!(sheet.rows.len(), 1 + 12 + 1);
    // 第 2 行就是第一个人（工号顺序），第 1 列是工资月份
    assert_eq!(
        sheet.cell(1, 0),
        &Value::Text("2027-01".to_string()),
        "工资月份写每一行"
    );

    let mut unit_total = Vec::new();
    let mut person_total = Vec::new();
    let mut illness_total = Vec::new();
    for (employee, employee_no, name, department, base_text) in [
        (jia, "T0001", "测试甲", "测试乙部", "4,000.00"),
        (yi, "T0002", "测试乙", "测试甲部", "40,000.00"),
    ] {
        let base_cents = yuan(base_text);
        let id_masked = rules.mask_id(&f.full_id_number(employee));
        let offset = if employee_no == "T0002" { 6 } else { 0 };
        for (kind_index, kind) in SocialKind::ALL.iter().enumerate() {
            let row = 1 + offset + kind_index;
            let want = expected_row(
                *kind,
                EnrollStatus::Own,
                Some(base_cents),
                &reference,
                rounding_of(&f, *kind),
            );
            let context = format!("{}（{employee_no}）的{}", name, kind.label());
            assert_eq!(
                sheet.cell(row, COLUMN_KIND),
                &Value::Text(kind.label().to_string()),
                "{context}：险种按参保信息页的显示顺序"
            );
            assert_eq!(
                sheet.cell(row, COLUMN_STATUS),
                &Value::Text("本单位缴".to_string()),
                "{context}：参保状态"
            );
            assert_person_cells(
                sheet,
                row,
                (employee_no, name, department, &id_masked),
                0,
                0,
            );
            assert_amount_cells(sheet, row, employee_no, *kind, Some(base_cents), &want);
            for (bag, value) in [
                (&mut unit_total, &want.unit),
                (&mut person_total, &want.person),
                (&mut illness_total, &want.illness),
            ] {
                if let Money::Cents(cents) = value {
                    bag.push(*cents);
                }
            }
        }
    }

    // 几个手算的数，确认上面比的是对的东西（甲低于下限按下限、乙高于上限按上限）
    let jia_medical = row_of(sheet, "T0001", SocialKind::Medical);
    assert_eq!(
        cents_of(sheet.cell(jia_medical, COLUMN_UNIT_AMOUNT)),
        47_360,
        "4,403.00 × 9.9% = 435.897 → 435.90，加大病单位 37.70 = 473.60"
    );
    assert_eq!(
        cents_of(sheet.cell(jia_medical, COLUMN_PERSON_AMOUNT)),
        8_806,
        "4,403.00 × 2% = 88.06"
    );
    assert_eq!(
        cents_of(sheet.cell(jia_medical, COLUMN_ILLNESS)),
        100,
        "大病个人固定加项 1.00"
    );
    let jia_pension = row_of(sheet, "T0001", SocialKind::Pension);
    assert_eq!(
        cents_of(sheet.cell(jia_pension, COLUMN_CLAMPED)),
        yuan("4,403.00"),
        "低于下限按下限"
    );
    assert_eq!(
        cents_of(sheet.cell(jia_pension, COLUMN_PERSON_AMOUNT)),
        35_224,
        "4,403.00 × 8% = 352.24"
    );
    let yi_hpf = row_of(sheet, "T0002", SocialKind::Hpf);
    assert_eq!(
        cents_of(sheet.cell(yi_hpf, COLUMN_CLAMPED)),
        yuan("32,543.00"),
        "公积金高于上限按上限"
    );
    // 公积金的参考值里缴存比例是**留空**的（5%～12% 自主申报，本单位值由使用者录）：
    // 比例和金额都是空格子，不是 0——截断后的基数照写
    assert_eq!(sheet.cell(yi_hpf, COLUMN_UNIT_RATE), &Value::Empty);
    assert_eq!(sheet.cell(yi_hpf, COLUMN_UNIT_AMOUNT), &Value::Empty);
    assert_eq!(sheet.cell(yi_hpf, COLUMN_PERSON_RATE), &Value::Empty);
    assert_eq!(sheet.cell(yi_hpf, COLUMN_PERSON_AMOUNT), &Value::Empty);
    let yi_pension = row_of(sheet, "T0002", SocialKind::Pension);
    assert_eq!(
        cents_of(sheet.cell(yi_pension, COLUMN_CLAMPED)),
        yuan("22,017.00"),
        "高于上限按上限"
    );
    // 大病只在医疗那一行带
    assert_eq!(
        sheet.cell(jia_pension, COLUMN_ILLNESS),
        &Value::Empty,
        "养老行没有大病加项"
    );

    // 表尾合计行：第一格"合计"，三个金额列合计，人的层面的两列空着
    let totals_row = sheet.rows.len() - 1;
    assert_eq!(sheet.cell(totals_row, 0), &Value::Text("合计".to_string()));
    assert_eq!(
        cents_of(sheet.cell(totals_row, COLUMN_UNIT_AMOUNT)),
        sum_cents(&unit_total),
        "单位部分合计 = 各行之和"
    );
    assert_eq!(
        cents_of(sheet.cell(totals_row, COLUMN_PERSON_AMOUNT)),
        sum_cents(&person_total),
        "个人部分合计 = 各行之和"
    );
    assert_eq!(
        cents_of(sheet.cell(totals_row, COLUMN_ILLNESS)),
        sum_cents(&illness_total),
        "大病加项合计 = 各行之和"
    );
    assert_eq!(
        sheet.cell(totals_row, COLUMN_CHARGED),
        &Value::Empty,
        "本月垫付不合计（每个人的每一行都是同一笔）"
    );
    assert_eq!(
        sheet.cell(totals_row, COLUMN_BALANCE),
        &Value::Empty,
        "累计未还余额不合计"
    );
    assert_eq!(sheet.cell(totals_row, COLUMN_EMPLOYEE_NO), &Value::Empty);
    // 合计行的大病加项本身对得上：两个医疗行各带 1.00 的个人固定金额
    assert_eq!(
        cents_of(sheet.cell(totals_row, COLUMN_ILLNESS)),
        200,
        "大病个人加项合计 = 2 人 × 1.00"
    );
}

/// "其他单位缴"的行单位部分写文字、个人部分留空（比例照写）；"不缴"的险种不出行；
/// 基数没登记的格子留空、不是 0（比例设置了也是空）；参保状态、备注照写。
#[test]
fn other_unit_none_and_missing_base_leave_the_right_cells() {
    let f = Fixture::new("statuses");
    let (first, second) = f.departments();
    f.seed_rules(true);
    let jia = f.on_duty_in("T0001", "测试甲", second);
    let yi = f.on_duty_in("T0002", "测试乙", first);
    let ding = f.on_duty_in("T0004", "测试丁", second);
    // 甲：全部本单位缴，基数 8,000.00；养老一段带说明
    for kind in SocialKind::ALL {
        let note = if kind == SocialKind::Pension {
            "测试备注甲"
        } else {
            ""
        };
        f.enroll(jia, kind, EnrollStatus::Own, "2026-01", None, note);
        f.base(jia, kind, "2026-01", None, "8,000.00");
    }
    // 乙：养老、失业"其他单位缴"（没有基数）；医疗、公积金本单位缴有基数；生育、工伤本单位缴但没登记基数
    f.enroll(
        yi,
        SocialKind::Pension,
        EnrollStatus::OtherUnit,
        "2026-01",
        None,
        "",
    );
    f.enroll(
        yi,
        SocialKind::Unemployment,
        EnrollStatus::OtherUnit,
        "2026-01",
        None,
        "",
    );
    for kind in [
        SocialKind::Medical,
        SocialKind::Maternity,
        SocialKind::Injury,
        SocialKind::Hpf,
    ] {
        f.enroll(yi, kind, EnrollStatus::Own, "2026-01", None, "");
    }
    f.base(yi, SocialKind::Medical, "2026-01", None, "8,000.00");
    f.base(yi, SocialKind::Hpf, "2026-01", None, "8,000.00");
    // 丁：五个险种本单位缴；公积金"不缴"——不出行
    for kind in [
        SocialKind::Pension,
        SocialKind::Medical,
        SocialKind::Unemployment,
        SocialKind::Maternity,
        SocialKind::Injury,
    ] {
        f.enroll(ding, kind, EnrollStatus::Own, "2026-01", None, "");
        f.base(ding, kind, "2026-01", None, "8,000.00");
    }
    f.enroll(
        ding,
        SocialKind::Hpf,
        EnrollStatus::None,
        "2026-01",
        None,
        "",
    );
    f.create();

    let (_, sheets) = f.export(MONTH, "状态", false);
    let sheet = &sheets[0];
    let reference = params();
    // 甲 6 行 + 乙 6 行 + 丁 5 行（公积金不缴，没有行）
    assert_eq!(sheet.rows.len(), 1 + 17 + 1);
    let hpf_rows = sheet
        .rows
        .iter()
        .filter(|row| matches!(&row[COLUMN_KIND], Value::Text(label) if label == SocialKind::Hpf.label()))
        .count();
    assert_eq!(hpf_rows, 2, "公积金：只有甲和乙的行，丁的「不缴」不出行");

    // 甲的养老一行带参保说明
    let jia_pension = row_of(sheet, "T0001", SocialKind::Pension);
    assert_eq!(
        sheet.cell(jia_pension, COLUMN_NOTE),
        &Value::Text("测试备注甲".to_string()),
        "参保说明写进备注列"
    );
    let jia_medical = row_of(sheet, "T0001", SocialKind::Medical);
    assert_eq!(
        sheet.cell(jia_medical, COLUMN_NOTE),
        &Value::Empty,
        "没填说明的是空格子"
    );

    // 乙的养老（其他单位缴）：单位部分是文字、个人部分留空，比例照写；没有基数，基数两格留空
    let yi_pension = row_of(sheet, "T0002", SocialKind::Pension);
    assert_eq!(
        sheet.cell(yi_pension, COLUMN_STATUS),
        &Value::Text("其他单位缴".to_string())
    );
    assert_eq!(
        sheet.cell(yi_pension, COLUMN_UNIT_AMOUNT),
        &Value::Text(OTHER_UNIT_LABEL.to_string())
    );
    assert_eq!(
        sheet.cell(yi_pension, COLUMN_PERSON_AMOUNT),
        &Value::Empty,
        "其他单位缴的个人部分留空"
    );
    assert_eq!(
        sheet.cell(yi_pension, COLUMN_UNIT_RATE),
        &Value::Text("16%".to_string()),
        "比例是设置了的信息，照写"
    );
    assert_eq!(
        sheet.cell(yi_pension, COLUMN_PERSON_RATE),
        &Value::Text("8%".to_string())
    );
    assert_eq!(sheet.cell(yi_pension, COLUMN_BASE), &Value::Empty);
    assert_eq!(sheet.cell(yi_pension, COLUMN_CLAMPED), &Value::Empty);

    // 乙的生育（本单位缴但没登记基数）：基数两格空、单位个人部分都空；比例是设置的 0%，照写
    let yi_maternity = row_of(sheet, "T0002", SocialKind::Maternity);
    let want = expected_row(
        SocialKind::Maternity,
        EnrollStatus::Own,
        None,
        &reference,
        Rounding::Cent,
    );
    assert_amount_cells(
        sheet,
        yi_maternity,
        "T0002",
        SocialKind::Maternity,
        None,
        &want,
    );
    assert_eq!(
        sheet.cell(yi_maternity, COLUMN_UNIT_RATE),
        &Value::Text("0%".to_string()),
        "生育单位比例参考值是 0%"
    );
    assert_eq!(
        sheet.cell(yi_maternity, COLUMN_PERSON_RATE),
        &Value::Text("0%".to_string())
    );

    // 乙的工伤（本单位缴、没登记基数、单位比例没设置）：单位比例和单位部分都是空格子、不写 0
    let yi_injury = row_of(sheet, "T0002", SocialKind::Injury);
    let want = expected_row(
        SocialKind::Injury,
        EnrollStatus::Own,
        None,
        &reference,
        Rounding::Cent,
    );
    assert_amount_cells(sheet, yi_injury, "T0002", SocialKind::Injury, None, &want);

    // 丁的五个险种照算（和领域层纯函数一致）
    for kind in [
        SocialKind::Pension,
        SocialKind::Medical,
        SocialKind::Unemployment,
        SocialKind::Maternity,
        SocialKind::Injury,
    ] {
        let row = row_of(sheet, "T0004", kind);
        let want = expected_row(
            kind,
            EnrollStatus::Own,
            Some(yuan("8,000.00")),
            &reference,
            rounding_of(&f, kind),
        );
        assert_amount_cells(sheet, row, "T0004", kind, Some(yuan("8,000.00")), &want);
    }
}

/// 本月垫付 = 这个人这个月程序自动记的欠款合计；累计未还余额 = 欠款台账的余额（含之前的月份、
/// 减去补扣）——两个数在这个人的每一行上都写。欠款与补扣都走真实路径：启用自动计算后算薪，
/// 实发为负自动记欠款，之后基数降低、实发转正的月份自动补扣。
#[test]
fn charged_and_balance_columns_follow_the_arrears_ledger() {
    let f = Fixture::new("arrears");
    let (_first, second) = f.departments();
    f.seed_rules(true);
    // 公积金的缴存比例参考值是留空的，这里按使用者录好 5%——补扣要把实发压成负数，得有它
    f.seed_hpf_rate();
    // 启用自动计算（S3 的用例）：五个代扣项目改成按基数和比例算
    f.service.enable_social_auto().expect("启用自动计算");
    let wu = f.early_retired_in("T0005", "测试戊", second);
    f.standard(wu, PayMethod::Monthly, "2026-01", "3,000.00");
    f.enroll_all_own(wu);
    // 基数 40,000.00：各项都顶到上下限，个人部分 3,895.75 > 生活费 3,000.00 → 税后为负（不收工会经费）
    for kind in SocialKind::ALL {
        f.base(wu, kind, "2026-01", Some("2027-02"), "40,000.00");
    }
    let mut reference = params();
    let hpf_rates =
        social::parse_social_rates(keys::RATE_HPF, r#"{"rate":"0.05"}"#, SocialKind::Hpf)
            .expect("公积金比例合法");
    reference
        .rates
        .insert(SocialKind::Hpf.as_str().to_string(), hpf_rates);

    // 2027-01：生活费 3,000 − 个人部分 3,895.75，税后 −895.75，税后为负不收工会经费，实发 −895.75，自动记欠款 895.75
    f.service
        .create_period(pay("2027-01"), day("2027-02-10"), None)
        .expect("新建 2027-01");
    f.service
        .calculate_payroll(pay("2027-01"))
        .expect("计算 2027-01");
    assert_eq!(
        f.service.arrears_balance(wu).expect("取余额"),
        89_575,
        "3,000.00 − 3,895.75 = −895.75"
    );
    let id_masked = MaskRules::default().mask_id(&f.full_id_number(wu));
    let (_, sheets) = f.export("2027-01", "欠款月", false);
    let sheet = &sheets[0];
    assert_eq!(sheet.rows.len(), 1 + 6 + 1);
    for kind in SocialKind::ALL {
        let row = row_of(sheet, "T0005", kind);
        assert_person_cells(
            sheet,
            row,
            ("T0005", "测试戊", "测试乙部", &id_masked),
            89_575,
            89_575,
        );
        let want = expected_row(
            kind,
            EnrollStatus::Own,
            Some(yuan("40,000.00")),
            &reference,
            rounding_of(&f, kind),
        );
        assert_amount_cells(sheet, row, "T0005", kind, Some(yuan("40,000.00")), &want);
    }

    // 2027-02：基数没变，实发还是负的，又记一笔；上个月的欠款不能本月补扣（实发为负不补）
    f.service
        .create_period(pay("2027-02"), day("2027-03-10"), None)
        .expect("新建 2027-02");
    f.service
        .calculate_payroll(pay("2027-02"))
        .expect("计算 2027-02");
    assert_eq!(
        f.service.arrears_balance(wu).expect("取余额"),
        179_150,
        "两个月的欠款累积"
    );
    let (_, sheets) = f.export("2027-02", "欠款月2", false);
    for kind in SocialKind::ALL {
        let row = row_of(&sheets[0], "T0005", kind);
        assert_person_cells(
            &sheets[0],
            row,
            ("T0005", "测试戊", "测试乙部", &id_masked),
            89_575,
            179_150,
        );
    }

    // 2027-03：基数降到 12,000.00（个人部分 1,837.00），税后 T = 1,163.00，工会经费 = 1,160 × 0.5% = 5.80
    // → 6.00，补扣前实发 1,157.00 → 自动补扣 1,157.00，余额剩 1,791.50 − 1,157.00 = 634.50；本月没有新欠款
    for kind in SocialKind::ALL {
        f.base(wu, kind, "2027-03", None, "12,000.00");
    }
    f.service
        .create_period(pay("2027-03"), day("2027-04-10"), None)
        .expect("新建 2027-03");
    f.service
        .calculate_payroll(pay("2027-03"))
        .expect("计算 2027-03");
    assert_eq!(
        f.service.arrears_balance(wu).expect("取余额"),
        63_450,
        "补扣 1,157.00 之后剩下的余额"
    );
    let (_, sheets) = f.export("2027-03", "补扣月", false);
    for kind in SocialKind::ALL {
        let row = row_of(&sheets[0], "T0005", kind);
        assert_person_cells(
            &sheets[0],
            row,
            ("T0005", "测试戊", "测试乙部", &id_masked),
            0,
            63_450,
        );
    }
    // 几个手算的数也核对一遍（12,000.00 在上下限之内，不截断）
    for (kind, want_unit, want_person) in [
        (SocialKind::Pension, 192_000i64, 96_000i64),
        (SocialKind::Medical, 118_800 + 3_770, 24_000),
        (SocialKind::Unemployment, 8_400, 3_600),
        (SocialKind::Hpf, 60_000, 60_000),
    ] {
        let row = row_of(&sheets[0], "T0005", kind);
        assert_eq!(
            cents_of(sheets[0].cell(row, COLUMN_UNIT_AMOUNT)),
            want_unit,
            "{}：单位部分",
            kind.label()
        );
        assert_eq!(
            cents_of(sheets[0].cell(row, COLUMN_PERSON_AMOUNT)),
            want_person,
            "{}：个人部分",
            kind.label()
        );
    }
}

/// 身份证号默认是掩码（文本格，按掩码规则参数走），勾了完整值才写档案上的号；
/// 日志摘要写月份、人数、行数，不写金额、不写路径，导出完整值时注明。
#[test]
fn id_numbers_are_masked_by_default_and_logging_follows_the_payroll_export() {
    let f = Fixture::new("mask");
    let (jia, yi) = scenario_two_own(&f, None);

    let (_, sheets) = f.export(MONTH, "默认", false);
    let sheet = &sheets[0];
    let rules = MaskRules::default();
    for (employee, employee_no) in [(jia, "T0001"), (yi, "T0002")] {
        let row = row_of(sheet, employee_no, SocialKind::Pension);
        let cell = sheet.cell(row, COLUMN_ID_NUMBER);
        let Value::Text(masked) = cell else {
            panic!("身份证号必须是文本格：{cell:?}")
        };
        assert!(masked.contains('*'), "默认是掩码：{masked}");
        assert_eq!(
            cell,
            &Value::Text(rules.mask_id(&f.full_id_number(employee))),
            "和掩码规则算出来的一样"
        );
    }

    let (_, sheets) = f.export(MONTH, "完整值", true);
    let sheet = &sheets[0];
    assert_eq!(
        sheet.cell(
            row_of(sheet, "T0001", SocialKind::Pension),
            COLUMN_ID_NUMBER
        ),
        &Value::Text(f.full_id_number(jia)),
        "勾了完整值写档案上的号"
    );
    assert_eq!(
        sheet.cell(
            row_of(sheet, "T0002", SocialKind::Pension),
            COLUMN_ID_NUMBER
        ),
        &Value::Text(f.full_id_number(yi))
    );

    let logs = f.export_logs();
    assert_eq!(logs.len(), 2, "两次导出两条日志");
    assert_eq!(logs[0].actor, BY);
    assert_eq!(logs[0].entity_id, MONTH, "对象编号是月份");
    assert_eq!(
        logs[0].summary,
        format!("导出 {MONTH} 社保缴费明细：2 人、12 行{REVEALED_NOTE}")
    );
    assert_eq!(
        logs[1].summary,
        format!("导出 {MONTH} 社保缴费明细：2 人、12 行")
    );
    for log in &logs {
        assert!(
            !log.summary.contains('.'),
            "摘要里不写金额（没有带小数点的数）：{}",
            log.summary
        );
        assert!(
            !log.summary.contains(".xlsx")
                && !log.summary.contains(&f.out("").display().to_string()),
            "摘要里不写文件路径：{}",
            log.summary
        );
    }
}

/// 已作废的月份不能导出（口径同工资表导出），也不记日志、不留文件。
#[test]
fn a_voided_month_is_rejected_without_a_log() {
    let f = Fixture::new("voided");
    scenario_two_own(&f, None);
    f.service
        .void_period(pay(MONTH), "测试：作废月份")
        .expect("作废月份");

    let path = f.out("已作废");
    let error = f
        .service
        .export_social_detail(pay(MONTH), &path, false)
        .expect_err("作废了就不能导出");
    let text = message_of(error);
    assert!(text.contains("已作废"), "{text}");
    assert!(!path.with_extension("xlsx").exists(), "不留文件");
    assert!(f.export_logs().is_empty(), "不记日志");
}

/// 已封账的月份照样能导出，数值和封账前导出的一样（明细不依赖计算，导出读的是参保、基数和参数）。
#[test]
fn a_closed_month_exports_the_same_figures() {
    let f = Fixture::new("closed");
    // 两个人各有一段年薪制标准（在建月份之前登，名单口径才一致），封账才过得去
    let (_jia, _yi) = scenario_two_own(&f, Some("72,000.00"));
    f.service.calculate_payroll(pay(MONTH)).expect("计算工资");
    let (_, before) = f.export(MONTH, "封账前", false);

    f.service
        .close_period(pay(MONTH), day(PAY_DATE), "测试封账说明")
        .expect("封账");
    let (_, after) = f.export(MONTH, "封账后", false);
    assert_eq!(after[0].rows, before[0].rows, "封账前后导出的行一模一样");
}

/// 建议文件名形如"公司简称社保缴费明细YYYYMM"，不含扩展名；公司简称没设置时留空；
/// 简称里文件名不许的字符换成下划线；取不到月份报"还没有建立"；只读，不记日志。
#[test]
fn file_names_carry_the_company_short_name_and_the_wage_month() {
    let f = Fixture::new("names");
    scenario_two_own(&f, None);

    // 没设置公司简称
    let names = f
        .service
        .export_file_names(pay(MONTH))
        .expect("取建议文件名");
    assert_eq!(names.social_detail, "社保缴费明细202701");

    // 设置了公司简称
    f.service
        .set_parameter("company.short_name", "示例", None, "测试：公司简称")
        .expect("设置公司简称");
    let names = f
        .service
        .export_file_names(pay(MONTH))
        .expect("取建议文件名");
    assert_eq!(names.social_detail, "示例社保缴费明细202701");

    // 简称里有文件名不许的字符
    f.service
        .set_parameter(
            "company.short_name",
            "示例/公司:测试",
            None,
            "测试：公司简称",
        )
        .expect("设置公司简称");
    let names = f
        .service
        .export_file_names(pay(MONTH))
        .expect("取建议文件名");
    assert_eq!(names.social_detail, "示例_公司_测试社保缴费明细202701");

    // 只读：成功一次、取不到一次，日志都不多一条（改参数自己记的那几条不算在内）
    let before = f.audit_count();
    f.service
        .export_file_names(pay(MONTH))
        .expect("取建议文件名");
    let error = f
        .service
        .export_file_names(pay("2027-03"))
        .expect_err("还没有建立这个月份");
    assert_eq!(message_of(error), "还没有建立 2027-03 的工资表");
    assert_eq!(f.audit_count(), before, "只读，不记日志");
}

/// 这个月没有任何参保记录：照样能导——表头加合计为 0 的合计行，日志写 0 人 0 行，不报错。
#[test]
fn a_month_without_any_enrollment_exports_header_and_zero_totals() {
    let f = Fixture::new("no_enrollment");
    f.departments();
    f.seed_rules(true);
    f.create();

    let path = f.out("没人");
    let result = f
        .service
        .export_social_detail(pay(MONTH), &path, false)
        .expect("没有参保记录也能导出");
    assert_eq!((result.employees, result.rows), (0, 0));
    let sheets = read(&path.with_extension("xlsx"));
    let sheet = &sheets[0];
    assert_eq!(sheet.name, SHEET_DETAIL);
    assert_eq!(
        sheet.header(),
        HEADERS.iter().map(|h| h.to_string()).collect::<Vec<_>>()
    );
    assert_eq!(sheet.rows.len(), 2, "表头一行加合计行");
    let totals_row = 1;
    assert_eq!(sheet.cell(totals_row, 0), &Value::Text("合计".to_string()));
    for column in [COLUMN_UNIT_AMOUNT, COLUMN_PERSON_AMOUNT, COLUMN_ILLNESS] {
        assert_eq!(cents_of(sheet.cell(totals_row, column)), 0, "合计为 0");
    }
    let logs = f.export_logs();
    assert_eq!(logs.len(), 1);
    assert_eq!(
        logs[0].summary,
        format!("导出 {MONTH} 社保缴费明细：0 人、0 行")
    );
}

/// 社保参数没设置齐（`rules.social` 是 `None`）：同样导表头加合计为 0 的合计行、写 0 人 0 行，
/// 不报错——不拿半套参数猜着算。
#[test]
fn missing_social_params_exports_the_same_empty_sheet() {
    let f = Fixture::new("no_params");
    let (_first, second) = f.departments();
    // 只登工资、个税的参数，十个 social.* 键一条都不登
    f.seed_rules(false);
    let jia = f.on_duty_in("T0001", "测试甲", second);
    f.enroll_all_own(jia);
    f.base(jia, SocialKind::Pension, "2026-01", None, "8,000.00");
    f.create();

    let path = f.out("没参数");
    let result = f
        .service
        .export_social_detail(pay(MONTH), &path, false)
        .expect("参数没设置齐也能导出");
    assert_eq!(
        (result.employees, result.rows),
        (0, 0),
        "不拿半套参数猜着算：不出行"
    );
    let sheets = read(&path.with_extension("xlsx"));
    assert_eq!(sheets[0].rows.len(), 2, "表头一行加合计行");
    let logs = f.export_logs();
    assert_eq!(logs.len(), 1);
    assert_eq!(
        logs[0].summary,
        format!("导出 {MONTH} 社保缴费明细：0 人、0 行")
    );
}
