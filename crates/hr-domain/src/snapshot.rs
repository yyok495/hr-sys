//! 封账快照的编码与解码、复算与比对（二期开发方案 2.6、3.3；领域分册 3.2、3.3）。
//!
//! 封账那一刻，每个人的全部输入编成一份 [`SnapshotDoc`]——格式版本号加只含他一个人的 [`PeriodInput`]——存进
//! `pay_snapshot.document_json`，算出来的那一行（[`PayLineResult`]）存进 `result_json`。以后核对时 [`replay`] 把输入解回来、
//! 原样交给和算薪**同一个** [`calculate`]，把结果和存的那一行逐项比。快照是自包含的：复算不查库，封账以后薪酬标准、
//! 扣除记录、规则怎么改都不影响；这里也没有公式、没有取整，唯一的计算就是那一次 `calculate`。
//!
//! "以后改了程序，旧快照重算的结果必须不变"靠两样守住：仓库里带一份编造的快照样例（`snapshot/sample-01.json`）和它的
//! 期望结果，单元测试每次都重算一遍；公式确实要变时升 [`SNAPSHOT_FORMAT`] 并同步更新样例，评审时看得见。
//! 格式版本认不出的快照 [`decode`] 直接报错，不猜着算。

use std::collections::BTreeSet;

use serde::{Deserialize, Serialize};

use crate::error::DomainError;
use crate::payroll_run::{PayLineResult, PeriodInput, calculate};

/// 快照文本的格式版本。
///
/// 凡是会让"同一段输入算出不同结果"的改动（公式、取整位置、某个字段含义变了）都要升它，并同步更新
/// `snapshot/sample-01.json` 和测试里的期望值——评审时看得到改了什么。只往后加字段、加了 `#[serde(default)]`
/// 而且不改计算结果的，不升版本。
///
/// 升了之后，比它早的快照就复算不了（[`decode`] 报认不出）：那时要把 [`decode`] 里"版本更早"的那句提示改成当时
/// 该说的话（是保留旧公式供复算，还是明确告诉使用者"旧月份不再复算"）。
pub const SNAPSHOT_FORMAT: u32 = 1;

/// 一个人封账那一刻的快照：格式版本号 + 只含这一个人的 [`PeriodInput`]。自包含，复算不查库。
///
/// 编码成 JSON 文本时字段名就是 Rust 的字段名；金额是整数"分"，日期 `YYYY-MM-DD`、年月 `YYYY-MM`，编号是整数——
/// 这些由各字段自己的 serde 实现负责（[`crate::pay_model`]），这里不另写一套。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SnapshotDoc {
    /// 格式版本；程序写出的永远是 [`SNAPSHOT_FORMAT`]。
    pub format: u32,
    /// 算这个人这个月工资用到的全部输入；`employees` 有且只有一个人。
    pub input: PeriodInput,
}

/// 复算和封账时存的对不上的某一处金额。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReplayDifference {
    /// 对不上的那一项的项目编码。
    pub item_code: String,
    /// 封账时存的数，单位"分"；存的那一行里没有这一项时是 0。
    pub stored_cents: i64,
    /// 按快照里的输入重算出来的数，单位"分"；重算的结果里没有这一项时是 0。
    pub replayed_cents: i64,
}

/// 一次复算的比对结果。
///
/// [`ReplayDiff::differences`] 只记金额的差异。计不计发、改过的计算项、备注的文字不一样，而金额都相等时，
/// `matched` 是 `false` 但 `differences` 是空的——所以判断"一致不一致"只看 `matched`，不要拿"`differences` 非空"当判据。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReplayDiff {
    /// 存的那一行和重算出来的那一行完全一样。
    pub matched: bool,
    /// 金额对不上的各处，按项目编码从小到大。
    pub differences: Vec<ReplayDifference>,
}

/// 把一个人的快照编成 JSON 文本（紧凑写法，一行）。
///
/// [`decode`] 读的时候要查的两条，写的时候就先拦住：格式版本只能是 [`SNAPSHOT_FORMAT`]（本程序不写别的版本），
/// `input.employees` 只能有一个人。所以这里编得出的文本一定读得回来、和原来的一样。
pub fn encode(doc: &SnapshotDoc) -> Result<String, DomainError> {
    if doc.format != SNAPSHOT_FORMAT {
        return Err(DomainError::general(format!(
            "快照的格式版本是 {}，本程序只会写 {SNAPSHOT_FORMAT}",
            doc.format
        )));
    }
    check_one_employee(doc.input.employees.len(), "要写入的快照")?;
    serde_json::to_string(doc).map_err(|error| {
        DomainError::general(format!("快照编码不成 JSON 文本（程序的问题）：{error}"))
    })
}

/// 把快照文本解回来。
///
/// 格式版本认不出来时直接报错，不猜着算——版本对不上，说明写它的程序和现在的不是一套公式，猜着算出来的结果
/// 和封账时存的比不出真假。读出来的必须是恰好一个人的输入。
pub fn decode(json: &str) -> Result<SnapshotDoc, DomainError> {
    let format = read_format(json)?;
    if format != SNAPSHOT_FORMAT {
        let hint = if format > SNAPSHOT_FORMAT {
            "它可能是更新的程序版本封的账，请先更新程序。"
        } else {
            "它可能已经损坏，或是更早版本的程序写的；本程序没有那一版的公式。"
        };
        return Err(unreadable(format!(
            "快照的格式版本是 {format}，本程序只认 {SNAPSHOT_FORMAT}，不猜着算。{hint}"
        )));
    }
    let doc = serde_json::from_str::<SnapshotDoc>(json).map_err(|error| {
        unreadable(format!(
            "格式版本 {SNAPSHOT_FORMAT} 的内容读不出来。原因：{error}"
        ))
    })?;
    check_one_employee(doc.input.employees.len(), "这份快照")?;
    Ok(doc)
}

/// 读 `pay_snapshot.result_json`：封账那一刻存的那一行（服务层复算时用）。
///
/// 它是程序自己写的，读不出来就是坏了：报错，不兜底成一行空的。
pub fn decode_result(json: &str) -> Result<PayLineResult, DomainError> {
    serde_json::from_str(json)
        .map_err(|error| DomainError::general(format!("封账时存的那一行结果读不出来：{error}")))
}

/// 把快照里的输入原样再算一遍，和封账时存的金额逐项比。格式版本认不出来时报错，不猜。
///
/// - 快照读不出来、整月的检查不过（工资项目坏了、缺参数……）→ 那个错误原样返回；
/// - 这个人复算时算不出来 → `Err`："复算时算不出来：{那条问题的文字}"。封账时这一行是算得出来的，
///   算不出来说明程序变了或快照坏了；
/// - 否则 [`ReplayDiff::matched`] 是"存的和重算的逐项一样"，金额上的每一处差异在 [`ReplayDiff::differences`] 里。
///
/// 只用快照里的内容，不查库、不读时钟。
pub fn replay(json: &str, stored: &PayLineResult) -> Result<ReplayDiff, DomainError> {
    let doc = decode(json)?;
    let output = calculate(&doc.input)?;
    if let Some(problem) = output.problems.first() {
        return Err(DomainError::general(format!(
            "复算时算不出来：{}",
            problem.error.message
        )));
    }
    let Some(line) = output.lines.first() else {
        return Err(unreadable("复算的结果里没有这一行".to_string()));
    };
    Ok(compare_lines(line, stored))
}

/// 逐项比两行：计不计发、改过的计算项、文字、实发，再按两边项目编码的并集逐个比金额（缺的一边按 0 记）。
/// 每一处金额的差异记一条 [`ReplayDifference`]，按项目编码从小到大；不是金额的几样不一样只让 `matched` 为 false。
fn compare_lines(replayed: &PayLineResult, stored: &PayLineResult) -> ReplayDiff {
    let mut matched = replayed.included == stored.included
        && replayed.overrides == stored.overrides
        && replayed.texts == stored.texts
        && replayed.net_cents == stored.net_cents;
    let codes: BTreeSet<&str> = replayed
        .amounts
        .keys()
        .chain(stored.amounts.keys())
        .map(String::as_str)
        .collect();
    let mut differences = Vec::new();
    for code in codes {
        let replayed_cents = replayed.amounts.get(code).copied().unwrap_or(0);
        let stored_cents = stored.amounts.get(code).copied().unwrap_or(0);
        if replayed_cents == stored_cents {
            continue;
        }
        matched = false;
        differences.push(ReplayDifference {
            item_code: code.to_string(),
            stored_cents,
            replayed_cents,
        });
    }
    ReplayDiff {
        matched,
        differences,
    }
}

/// 一份快照只装一个人：[`replay`] 拿"那个人的那一行"去比，多了少了都对不上。
fn check_one_employee(count: usize, what: &str) -> Result<(), DomainError> {
    if count == 1 {
        return Ok(());
    }
    Err(DomainError::general(format!(
        "{what}里应当只有一个人的输入，现在有 {count} 个"
    )))
}

/// 先只读格式版本号。文本根本不是 JSON、或读不出一个整数的 `format`，都在这里报"认不出"——
/// 不等到解整份内容时才报一个看不懂的字段错误。
fn read_format(json: &str) -> Result<u32, DomainError> {
    let value: serde_json::Value = serde_json::from_str(json).map_err(|error| {
        unreadable(format!(
            "它不是合法的 JSON 文本，读不出格式版本。原因：{error}"
        ))
    })?;
    let Some(format) = value.get("format").and_then(serde_json::Value::as_u64) else {
        return Err(unreadable(format!(
            "读不出格式版本（\"format\" 应是 {SNAPSHOT_FORMAT} 这样的整数）"
        )));
    };
    // 超出 u32 的版本号只能是坏数据：按"版本对不上"报，报出来的数字就是文件里写的那个
    u32::try_from(format).map_err(|_| {
        unreadable(format!(
            "快照的格式版本是 {format}，本程序只认 {SNAPSHOT_FORMAT}，不猜着算。"
        ))
    })
}

/// 快照读不出来时的错误：不针对哪个字段，文字直接给使用者看。
fn unreadable(detail: impl std::fmt::Display) -> DomainError {
    DomainError::general(format!("认不出这份快照：{detail}"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeMap;

    use jiff::civil::Date;
    use serde_json::{Value, json};

    use crate::dates::YearMonth;
    use crate::model::{EmployeeId, ItemStatus};
    use crate::pay_model::codes::pay_item as p;
    use crate::pay_model::{
        AdjustmentKind, PayFormula, PayMemberId, PayMethod, PayMonth, TaxMethod, TaxPeriod,
    };
    use crate::payroll_run::{AdjustmentInput, EmployeePayInput, EmployeeTaxContext, StandardRef};
    use crate::tax::{TaxHistory, TaxPeriodAmounts};

    fn ym(year: i16, month: i8) -> YearMonth {
        YearMonth::new(year, month).expect("测试用的年月")
    }

    /// 仓库里那份编造的快照样例（领域分册 3.4）：一个年薪制的人（某乙）2027-03 的工资，次月发放。
    /// 数据全部编造。排版成多行是为了便于评审；下面断言的是解码之后的值和重算的结果，不是文件的字节。
    const SAMPLE: &str = include_str!("snapshot/sample-01.json");

    /// 不计发的人的个税上下文：服务层装配成零，只有扣缴端税额照名单行（这里当作 0）。
    const ZERO_TAX: EmployeeTaxContext = EmployeeTaxContext {
        history: TaxHistory {
            income_cents: 0,
            special_deduction_cents: 0,
            extra_deduction_cents: 0,
            tax_paid_cents: 0,
            months_employed: 0,
        },
        sibling: None,
        already_withheld_cents: 0,
        claims_month: true,
        extra_deduction_cents: 0,
        agent_tax_cents: Some(0),
    };

    /// 样例重算出来应当得到的那一行（领域分册 3.4 的期望结果，金额单位"分"）。
    fn expected_line() -> PayLineResult {
        let amounts: [(&str, i64); 18] = [
            (p::ANNUAL_SALARY, 36_000_000),
            (p::FIXED_WAGE, 1_200_000),
            (p::ADVANCE_PERFORMANCE, 540_000),
            (p::ATTENDANCE_DEDUCTION, 30_000),
            (p::VILLAGE_ALLOWANCE, 50_000),
            (p::SOCIAL_PENSION, 80_000),
            (p::SOCIAL_PENSION_OTHER, 10_000),
            (p::SOCIAL_UNEMPLOYMENT, 2_000),
            (p::SOCIAL_MEDICAL, 10_000),
            (p::SOCIAL_CRITICAL_ILLNESS, 100),
            // 录入 1,234.56，到元、四舍五入
            (p::SOCIAL_HPF, 123_500),
            (p::GROSS_PAY, 1_760_000),
            (p::SOCIAL_TOTAL, 225_600),
            // 累计应纳税所得额 35,332.00 × 3% − 已预扣 506.64
            (p::INCOME_TAX, 55_332),
            (p::DEDUCTION_TOTAL, 280_932),
            (p::AFTER_TAX, 1_479_068),
            // 14,790.00 × 0.5% = 73.95，到元
            (p::UNION_FEE, 7_400),
            // 14,790.68 − 74.00 + 并入当月、不计入应发的补发 10,000.00
            (p::NET_PAY, 2_471_668),
        ];
        PayLineResult {
            employee_id: EmployeeId(2),
            included: true,
            amounts: amounts
                .into_iter()
                .map(|(code, cents)| (code.to_string(), cents))
                .collect(),
            texts: [(p::REMARK.to_string(), "三月起执行新标准".to_string())]
                .into_iter()
                .collect(),
            overrides: Vec::new(),
            net_cents: Some(2_471_668),
        }
    }

    /// 样例解码之后的文档。
    fn sample_doc() -> SnapshotDoc {
        decode(SAMPLE).expect("样例解得回来")
    }

    /// 样例读成可以随便改动的 JSON（改完用 [`text_of`] 写回文本）。
    fn sample_value() -> Value {
        serde_json::from_str(SAMPLE).expect("样例是合法的 JSON")
    }

    /// JSON 写回文本。
    fn text_of(value: &Value) -> String {
        serde_json::to_string(value).expect("写得回 JSON 文本")
    }

    /// 差异清单压成（项目编码、存的数、重算的数），便于逐条比。
    fn short(diff: &ReplayDiff) -> Vec<(&str, i64, i64)> {
        diff.differences
            .iter()
            .map(|difference| {
                (
                    difference.item_code.as_str(),
                    difference.stored_cents,
                    difference.replayed_cents,
                )
            })
            .collect()
    }

    /// 把某个人手工项里某一格换成别的数（这一格要在清单里）。
    fn retype(employee: &mut EmployeePayInput, code: &str, cents: i64) {
        let entry = employee
            .manual
            .iter_mut()
            .find(|(entry, _)| entry == code)
            .unwrap_or_else(|| panic!("样例里有 {code} 这一格"));
        entry.1 = Some(cents);
    }

    // ---------- 编解码 ----------

    #[test]
    fn encode_and_decode_round_trip() {
        // 乙的快照：3 月 15 日起在职（在职计薪 13 天）、一笔补发、一个改过的 R
        let mut doc = sample_doc();
        let yi = &mut doc.input.employees[0];
        yi.employed = Some((
            Date::new(2027, 3, 15).expect("测试用的日期"),
            Date::new(2027, 3, 31).expect("测试用的日期"),
        ));
        yi.overrides.push((p::INCOME_TAX.to_string(), 30_000));
        yi.tax.agent_tax_cents = Some(30_000);
        assert_eq!(yi.adjustments.len(), 1, "样例里本来就有一笔补发");

        let text = encode(&doc).expect("编码得出");
        let value: Value = serde_json::from_str(&text).expect("编码得出的是 JSON");
        assert_eq!(
            value["input"]["employees"][0]["employed"],
            json!(["2027-03-15", "2027-03-31"]),
            "在职起止写成两个 YYYY-MM-DD"
        );
        assert_eq!(
            value["input"]["employees"][0]["adjustments"][0],
            json!({"id":31,"kind":"back_pay","amount_cents":1000000,"tax_method":"merged","category":null,"in_gross":false,"in_union_base":false}),
            "调整记录：种类、计税方式用存库文字，名目没有时是 null"
        );
        assert_eq!(
            value["input"]["employees"][0]["overrides"],
            json!([["income_tax", 30000]])
        );
        assert_eq!(
            decode(&text).expect("自己写出的文本读得回来"),
            doc,
            "编解码往返之后和原来的一样"
        );
    }

    #[test]
    fn dates_months_and_ids_are_written_as_text_and_numbers() {
        // 二期开发方案 2.6：快照里的日期是 YYYY-MM-DD、年月是 YYYY-MM，编号是整数
        let value: Value = serde_json::from_str(&encode(&sample_doc()).expect("编码得出"))
            .expect("编码得出的是 JSON");
        let input = &value["input"];
        let yi = &input["employees"][0];
        assert_eq!(input["month"], json!("2027-03"));
        assert_eq!(input["tax_period"], json!("2027-04"));
        assert_eq!(yi["standard"]["effective_from"], json!("2027-01"));
        assert_eq!(yi["standard"]["id"], json!(7));
        assert_eq!(input["rules"][0]["effective_from"], json!("2027-01"));
        assert_eq!(yi["employed"], json!(null), "整月在职是 null");
        // 编号类型（员工、名单、工资项目、参数）都是整数
        assert_eq!(yi["employee_id"], json!(2));
        assert_eq!(yi["member_id"], json!(12));
        assert_eq!(input["items"][0]["id"], json!(1));
        assert_eq!(input["rules"][0]["id"], json!(1));
        // 金额是整数"分"；没填的手工项是 null；参数的值是原文
        assert_eq!(yi["standard"]["amount_cents"], json!(36_000_000));
        assert_eq!(yi["manual"][0], json!(["attendance_deduction", 30000]));
        assert_eq!(yi["manual"][5], json!(["social_unemployment_other", null]));
        assert_eq!(input["rules"][0]["value_text"], json!("0.40"));
        assert_eq!(input["rules"][8]["value_text"], json!("21.75"));
        assert_eq!(
            input["rules"][11]["rule_key"],
            json!("tax.withholding_table")
        );
    }

    #[test]
    fn sample_decodes_with_the_current_format() {
        let doc = sample_doc();
        assert_eq!(doc.format, SNAPSHOT_FORMAT);
        assert_eq!(doc.input.employees.len(), 1);
    }

    #[test]
    fn sample_is_the_documented_example() {
        // 领域分册 3.4 的那张表：样例改了要连着这里的期望值一起改，评审时才看得到
        let doc = sample_doc();
        let input = &doc.input;
        assert_eq!(
            input.month,
            PayMonth::new(2027, 3).expect("测试用的工资月份")
        );
        assert_eq!(
            input.tax_period,
            TaxPeriod::new(2027, 4).expect("测试用的税款所属期")
        );
        assert_eq!(
            input
                .items
                .iter()
                .map(|item| item.code.as_str())
                .collect::<Vec<_>>(),
            p::PRESET,
            "25 个预置项目，按预置的顺序"
        );
        assert!(input.items.iter().all(|item| {
            item.status == ItemStatus::Active && item.builtin && !item.in_union_base
        }));
        let keys: Vec<&str> = input
            .rules
            .iter()
            .map(|rule| rule.rule_key.as_str())
            .collect();
        assert_eq!(
            keys,
            [
                "pay.fixed_ratio",
                "pay.performance_ratio",
                "pay.advance_ratio",
                "pay.union_ratio",
                "pay.union_base",
                "pay.union_round_base",
                "pay.union_round_fee",
                "pay.proration_basis",
                "pay.month_paid_days",
                "pay.close_change_ratio",
                "tax.basic_deduction",
                "tax.withholding_table",
            ],
            "计算要用的 12 个键各一版，不带 pay.holidays"
        );
        assert!(
            input
                .rules
                .iter()
                .all(|rule| rule.effective_from == ym(2027, 1) && !rule.voided)
        );

        let yi = &input.employees[0];
        assert_eq!(yi.employee_id, EmployeeId(2));
        assert_eq!(yi.employee_no, "T0002");
        assert_eq!(yi.name, "某乙");
        assert_eq!(yi.department_name, "综合部");
        assert_eq!(yi.member_id, Some(PayMemberId(12)));
        assert_eq!(yi.pay_method, PayMethod::Annual);
        assert!(yi.included);
        assert_eq!(
            yi.standard,
            Some(StandardRef {
                id: 7,
                effective_from: ym(2027, 1),
                amount_cents: 36_000_000,
            })
        );
        assert_eq!(yi.employed, None, "整月在职");
        assert_eq!(
            yi.manual,
            vec![
                (p::ATTENDANCE_DEDUCTION.to_string(), Some(30_000)),
                (p::VILLAGE_ALLOWANCE.to_string(), Some(50_000)),
                (p::SOCIAL_PENSION.to_string(), Some(80_000)),
                (p::SOCIAL_PENSION_OTHER.to_string(), Some(10_000)),
                (p::SOCIAL_UNEMPLOYMENT.to_string(), Some(2_000)),
                (p::SOCIAL_UNEMPLOYMENT_OTHER.to_string(), None),
                (p::SOCIAL_MEDICAL.to_string(), Some(10_000)),
                (p::SOCIAL_CRITICAL_ILLNESS.to_string(), Some(100)),
                (p::SOCIAL_HPF.to_string(), Some(123_456)),
            ]
        );
        assert_eq!(
            yi.texts,
            vec![(p::REMARK.to_string(), "三月起执行新标准".to_string())]
        );
        assert_eq!(
            yi.adjustments,
            vec![AdjustmentInput {
                id: 31,
                kind: AdjustmentKind::BackPay,
                amount_cents: 1_000_000,
                tax_method: TaxMethod::Merged,
                category: None,
                in_gross: false,
                in_union_base: false,
            }]
        );
        assert!(yi.overrides.is_empty());
        let tax = &yi.tax;
        assert_eq!(
            tax.history,
            TaxHistory {
                income_cents: 3_520_000,
                special_deduction_cents: 431_200,
                extra_deduction_cents: 400_000,
                tax_paid_cents: 50_664,
                months_employed: 2,
            }
        );
        assert_eq!(tax.sibling, None);
        assert_eq!(tax.already_withheld_cents, 0);
        assert!(tax.claims_month);
        assert_eq!(tax.extra_deduction_cents, 200_000);
        assert_eq!(tax.agent_tax_cents, None);
    }

    #[test]
    fn sample_round_trips_through_encode() {
        let first = sample_doc();
        let second = decode(&encode(&first).expect("编码得出")).expect("读得回来");
        assert_eq!(second, first);
    }

    #[test]
    fn a_document_with_more_than_one_employee_is_rejected() {
        // 两个人：读的时候报错
        let mut value = sample_value();
        let second = value["input"]["employees"][0].clone();
        value["input"]["employees"]
            .as_array_mut()
            .expect("employees 是数组")
            .push(second);
        let error = decode(&text_of(&value)).expect_err("两个人的快照要报错");
        assert_eq!(error.field, None);
        assert!(error.message.contains("2 个"), "{error}");
        // 写的时候也不写
        let mut doc = sample_doc();
        doc.input.employees.push(doc.input.employees[0].clone());
        assert!(encode(&doc).is_err(), "encode 不写两个人的快照");
        // 一个人都没有同样不行
        let mut value = sample_value();
        value["input"]["employees"] = json!([]);
        let error = decode(&text_of(&value)).expect_err("没有人的快照要报错");
        assert!(error.message.contains("0 个"), "{error}");
    }

    #[test]
    fn encode_only_writes_the_current_format() {
        let mut doc = sample_doc();
        doc.format = SNAPSHOT_FORMAT + 1;
        let error = encode(&doc).expect_err("本程序不写别的格式版本");
        assert!(error.message.contains("格式版本"), "{error}");
    }

    /// 第 1 步封的快照里没有 `social` 字段（参保与基数是二期第 2 步加的输入）：
    /// 读出来必须是空清单，复算走手工项那条路、不触发任何社保逻辑（旧快照复算的关键之一）。
    #[test]
    fn an_old_snapshot_has_no_social_input() {
        let yi = &sample_doc().input.employees[0];
        assert!(yi.social.is_empty(), "缺的 social 读成空清单");
    }

    #[test]
    fn fields_added_later_default_when_missing() {
        // 从一份这三样都有值的快照里删掉 overrides、employed、tax.agent_tax_cents
        let mut doc = sample_doc();
        let yi = &mut doc.input.employees[0];
        yi.employed = Some((
            Date::new(2027, 3, 15).expect("测试用的日期"),
            Date::new(2027, 3, 31).expect("测试用的日期"),
        ));
        yi.overrides.push((p::INCOME_TAX.to_string(), 30_000));
        yi.tax.agent_tax_cents = Some(30_000);
        let mut value: Value =
            serde_json::from_str(&encode(&doc).expect("编码得出")).expect("编码得出的是 JSON");
        let entry = value["input"]["employees"][0]
            .as_object_mut()
            .expect("是一格对象");
        assert!(entry.remove("overrides").is_some());
        assert!(entry.remove("employed").is_some());
        entry
            .get_mut("tax")
            .expect("有 tax")
            .as_object_mut()
            .expect("tax 是对象")
            .remove("agent_tax_cents");

        let mut decoded = decode(&text_of(&value)).expect("缺了后来加的字段也要读得出来");
        let yi = &mut decoded.input.employees[0];
        assert!(yi.overrides.is_empty(), "缺的 overrides 读成空");
        assert_eq!(yi.employed, None, "缺的 employed 读成整月在职");
        assert_eq!(yi.tax.agent_tax_cents, None, "缺的扣缴端税额读成没有");
        // 其余各字段原样
        let mut expected = doc;
        let yi = &mut expected.input.employees[0];
        yi.overrides.clear();
        yi.employed = None;
        yi.tax.agent_tax_cents = None;
        assert_eq!(decoded, expected);
    }

    #[test]
    fn unknown_format_is_rejected_without_guessing() {
        for format in [2_u64, 0_u64] {
            let mut value = sample_value();
            value["format"] = json!(format);
            let text = text_of(&value);
            let error = decode(&text).expect_err("版本对不上要报错，不猜着算");
            assert_eq!(error.field, None, "不针对哪个字段：{error}");
            assert!(error.message.contains("格式版本"), "{error}");
            assert!(error.message.contains("认不出"), "{error}");
            assert!(
                error.message.contains(&format!(
                    "快照的格式版本是 {format}，本程序只认 {SNAPSHOT_FORMAT}"
                )),
                "{error}"
            );
            // 复算同样认不出
            let error = replay(&text, &expected_line()).expect_err("复算也不猜着算");
            assert!(
                error
                    .message
                    .contains(&format!("快照的格式版本是 {format}")),
                "{error}"
            );
        }
        // 更新的版本才提示更新程序
        let mut value = sample_value();
        value["format"] = json!(SNAPSHOT_FORMAT + 1);
        let error = decode(&text_of(&value)).expect_err("版本对不上要报错");
        assert!(error.message.contains("请先更新程序"), "{error}");

        // 不是 JSON、读不出格式版本的，一律"认不出"，不去猜内容
        for text in [
            "",
            "不是 JSON 的文字",
            "{",
            "[]",
            "{}",
            r#"{"input":{}}"#,
            r#"{"format":"1"}"#,
            r#"{"format":1.5}"#,
            r#"{"format":-1}"#,
            r#"{"format":4294967296}"#,
        ] {
            let error = decode(text).expect_err("读不出格式版本要报错");
            assert!(error.message.contains("格式版本"), "{text:?} → {error}");
            assert!(error.message.contains("认不出"), "{text:?} → {error}");
            assert_eq!(error.field, None, "{text:?} → {error}");
        }
    }

    #[test]
    fn a_format_one_document_that_cannot_be_read_is_unreadable_not_guessed() {
        // 版本对得上、内容坏了：报读不出来，带着出错的地方
        let mut value = sample_value();
        value["input"]["month"] = json!("2027年3月");
        let error = decode(&text_of(&value)).expect_err("年月的写法不对要报错");
        assert!(error.message.contains("认不出"), "{error}");
        assert!(error.message.contains("读不出来"), "{error}");
        assert!(error.message.contains("2027年3月"), "{error}");

        // 版本对不上时先报版本，不会被内容里的错误盖过去
        value["format"] = json!(2);
        let error = decode(&text_of(&value)).expect_err("先报版本");
        assert!(
            error.message.contains("快照的格式版本是 2，本程序只认 1"),
            "{error}"
        );
    }

    // ---------- 复算 ----------

    #[test]
    fn sample_replays_to_the_stored_result() {
        let diff = replay(SAMPLE, &expected_line()).expect("样例复算得出来");
        assert_eq!(
            diff,
            ReplayDiff {
                matched: true,
                differences: Vec::new(),
            }
        );
        // 整行（连文字、实发、改过的计算项）都和期望值一样，不只是金额
        let output = calculate(&sample_doc().input).expect("样例算得出来");
        assert!(output.problems.is_empty(), "{:?}", output.problems);
        assert_eq!(output.lines.len(), 1);
        assert_eq!(output.lines[0], expected_line());
    }

    #[test]
    fn a_changed_manual_item_shows_up_as_differences() {
        // 考勤扣款从 300.00 改成 200.00：六处金额跟着变，每处带着项目编码、存的数、重算的数
        let mut doc = sample_doc();
        retype(&mut doc.input.employees[0], p::ATTENDANCE_DEDUCTION, 20_000);
        let text = encode(&doc).expect("编码得出");
        let diff = replay(&text, &expected_line()).expect("复算得出来");
        assert!(!diff.matched, "改过一个手工项就不一致");
        assert_eq!(
            short(&diff),
            vec![
                (p::AFTER_TAX, 1_479_068, 1_488_768),
                (p::ATTENDANCE_DEDUCTION, 30_000, 20_000),
                (p::DEDUCTION_TOTAL, 280_932, 281_232),
                (p::GROSS_PAY, 1_760_000, 1_770_000),
                (p::INCOME_TAX, 55_332, 55_632),
                (p::NET_PAY, 2_471_668, 2_481_368),
            ],
            "六处差异，按项目编码从小到大"
        );
        // 工会经费不在其中：14,790.00 和 14,890.00 取整后都是 74.00
        assert!(
            diff.differences
                .iter()
                .all(|difference| difference.item_code != p::UNION_FEE)
        );
    }

    #[test]
    fn a_missing_key_is_reported_as_zero() {
        // 存的那一行少了驻村补贴：按 0 和重算的 50.00 比
        let mut stored = expected_line();
        stored.amounts.remove(p::VILLAGE_ALLOWANCE);
        let diff = replay(SAMPLE, &stored).expect("复算得出来");
        assert!(!diff.matched);
        assert_eq!(short(&diff), vec![(p::VILLAGE_ALLOWANCE, 0, 50_000)]);
    }

    #[test]
    fn an_extra_stored_key_is_reported_as_zero_on_the_replayed_side() {
        // 反过来：存的那一行多出一格重算没有的
        let mut stored = expected_line();
        stored.amounts.insert(p::FIXED_AMOUNT.to_string(), 1_000);
        let diff = replay(SAMPLE, &stored).expect("复算得出来");
        assert!(!diff.matched);
        assert_eq!(short(&diff), vec![(p::FIXED_AMOUNT, 1_000, 0)]);
    }

    #[test]
    fn a_tampered_result_is_not_matched() {
        let mut stored = expected_line();
        stored.net_cents = Some(0);
        let diff = replay(SAMPLE, &stored).expect("复算得出来");
        assert!(!diff.matched, "实发被改过就不一致");
    }

    #[test]
    fn a_difference_in_non_amount_fields_is_matched_false() {
        // 三样不是金额的内容各改一次：金额都相等，所以没有差异条目，但 matched 是 false
        let mut included = expected_line();
        included.included = false;
        let mut overrides = expected_line();
        overrides.overrides.push(p::INCOME_TAX.to_string());
        let mut texts = expected_line();
        texts
            .texts
            .insert(p::REMARK.to_string(), "改过的备注".to_string());
        for stored in [&included, &overrides, &texts] {
            let diff = replay(SAMPLE, stored).expect("复算得出来");
            assert!(!diff.matched, "不是金额的差异也算不一致");
            assert!(diff.differences.is_empty(), "表达不成金额差异的不记条目");
        }
    }

    #[test]
    fn replay_fails_when_the_line_no_longer_computes() {
        // 加一笔"单独计税"的发放：封账时存得下，现在的程序算不了这个人
        let mut doc = sample_doc();
        doc.input.employees[0].adjustments.push(AdjustmentInput {
            id: 32,
            kind: AdjustmentKind::OneOff,
            amount_cents: 50_000,
            tax_method: TaxMethod::Separate,
            category: None,
            in_gross: false,
            in_union_base: false,
        });
        let error =
            replay(&encode(&doc).expect("编码得出"), &expected_line()).expect_err("算不出来要报错");
        assert_eq!(error.field, None, "{error}");
        assert!(error.message.contains("复算时算不出来"), "{error}");
        assert!(error.message.contains("单独计税"), "{error}");

        // 没有薪酬标准的人也一样
        let mut doc = sample_doc();
        doc.input.employees[0].standard = None;
        let error =
            replay(&encode(&doc).expect("编码得出"), &expected_line()).expect_err("算不出来要报错");
        assert!(error.message.contains("复算时算不出来"), "{error}");
        assert!(error.message.contains("薪酬标准"), "{error}");
    }

    #[test]
    fn a_broken_month_is_reported_with_its_own_error() {
        // 整月的问题（工资项目坏了、缺参数）是 calculate 的错误，原样返回
        let mut doc = sample_doc();
        doc.input
            .items
            .retain(|item| item.formula != Some(PayFormula::Gross));
        let error =
            replay(&encode(&doc).expect("编码得出"), &expected_line()).expect_err("缺公式槽要报错");
        assert_eq!(error.field, Some("items"));
        assert!(error.message.contains("应发工资"), "{error}");

        let mut doc = sample_doc();
        doc.input
            .rules
            .retain(|rule| rule.rule_key != "pay.fixed_ratio");
        let error =
            replay(&encode(&doc).expect("编码得出"), &expected_line()).expect_err("缺参数要报错");
        assert_eq!(error.field, Some("pay.fixed_ratio"));
        assert!(error.message.contains("还没有设置"), "{error}");
    }

    #[test]
    fn a_member_who_is_not_paid_replays_to_an_empty_line() {
        // 不计发的人也有一行快照：金额为空、实发为空、文字原样带回
        let mut doc = sample_doc();
        let yi = &mut doc.input.employees[0];
        yi.included = false;
        yi.tax = ZERO_TAX;
        let text = encode(&doc).expect("编码得出");
        let stored = PayLineResult {
            employee_id: EmployeeId(2),
            included: false,
            amounts: BTreeMap::new(),
            texts: [(p::REMARK.to_string(), "三月起执行新标准".to_string())]
                .into_iter()
                .collect(),
            overrides: Vec::new(),
            net_cents: None,
        };
        assert_eq!(
            replay(&text, &stored).expect("复算得出来"),
            ReplayDiff {
                matched: true,
                differences: Vec::new(),
            }
        );
        // 拿"计发"的那一行来比就不一致
        let diff = replay(&text, &expected_line()).expect("复算得出来");
        assert!(!diff.matched);
        assert_eq!(short(&diff).len(), 18, "存的 18 格对重算的空行，逐格都差");
    }

    #[test]
    fn a_december_wage_paid_in_january_replays_from_a_zero_history() {
        // 跨年的那一个月：2026-12 的工资 2027-01 发放，税款所属期是新一年的第一期，累计从零起算
        let mut doc = sample_doc();
        doc.input.month = PayMonth::new(2026, 12).expect("测试用的工资月份");
        doc.input.tax_period = TaxPeriod::new(2027, 1).expect("测试用的税款所属期");
        let earlier = ym(2026, 1);
        for rule in &mut doc.input.rules {
            rule.effective_from = earlier;
        }
        let yi = &mut doc.input.employees[0];
        yi.standard.as_mut().expect("有薪酬标准").effective_from = earlier;
        yi.tax.history = TaxHistory::default();
        let text = encode(&doc).expect("编码得出");
        let value: Value = serde_json::from_str(&text).expect("编码得出的是 JSON");
        assert_eq!(value["input"]["month"], json!("2026-12"));
        assert_eq!(value["input"]["tax_period"], json!("2027-01"));
        assert_eq!(
            value["input"]["rules"][0]["effective_from"],
            json!("2026-01")
        );
        assert_eq!(decode(&text).expect("读得回来"), doc);
        // 新一年从零起算：应税 18,444.00 × 3% = 553.32，各项恰好和样例相同（样例的累计应税多出的 16,888.00
        // 已由之前两期按 3% 扣过 506.64）
        let diff = replay(&text, &expected_line()).expect("复算得出来");
        assert!(diff.matched, "{diff:?}");
    }

    #[test]
    fn the_second_payment_in_a_tax_period_round_trips_and_replays() {
        // 同一税款所属期的第二笔：前一笔的三项在 sibling 里、它已预扣 253.32、本笔不再认领月份和扣除额
        let mut doc = sample_doc();
        let tax = &mut doc.input.employees[0].tax;
        tax.history = TaxHistory {
            income_cents: 0,
            special_deduction_cents: 0,
            extra_deduction_cents: 0,
            tax_paid_cents: 0,
            months_employed: 1,
        };
        tax.sibling = Some(TaxPeriodAmounts {
            income_cents: 1_760_000,
            special_deduction_cents: 215_600,
            extra_deduction_cents: 200_000,
        });
        tax.already_withheld_cents = 25_332;
        tax.claims_month = false;
        tax.extra_deduction_cents = 0;
        let text = encode(&doc).expect("编码得出");
        let value: Value = serde_json::from_str(&text).expect("编码得出的是 JSON");
        let tax = &value["input"]["employees"][0]["tax"];
        assert_eq!(
            tax["sibling"],
            json!({"income_cents":1760000,"special_deduction_cents":215600,"extra_deduction_cents":200000})
        );
        assert_eq!(tax["already_withheld_cents"], json!(25_332));
        assert_eq!(tax["claims_month"], json!(false));
        assert_eq!(decode(&text).expect("读得回来"), doc);
        // 两笔合并：收入 45,200.00（前一笔 17,600.00 + 本笔 27,600.00，含并入当月的补发）− 减除费用 5,000.00
        // （一期只计一次）− 专项扣除 4,312.00 − 其他扣除 2,000.00（前一笔已经认领，本笔是 0）
        // = 33,888.00 × 3% = 1,016.64，减去前一笔的 253.32 是 763.32；
        // 税后 14,580.68 → 基数 14,580.00 × 0.5% = 72.90 → 工会经费 73.00；实发 14,580.68 − 73.00 + 10,000.00
        let mut stored = expected_line();
        stored.amounts.insert(p::INCOME_TAX.to_string(), 76_332);
        stored
            .amounts
            .insert(p::DEDUCTION_TOTAL.to_string(), 301_932);
        stored.amounts.insert(p::AFTER_TAX.to_string(), 1_458_068);
        stored.amounts.insert(p::UNION_FEE.to_string(), 7_300);
        stored.amounts.insert(p::NET_PAY.to_string(), 2_450_768);
        stored.net_cents = Some(2_450_768);
        assert_eq!(
            replay(&text, &stored).expect("复算得出来"),
            ReplayDiff {
                matched: true,
                differences: Vec::new(),
            }
        );
    }

    // ---------- 封账时存的那一行 ----------

    #[test]
    fn stored_result_decodes_from_json() {
        let expected = expected_line();
        let text = serde_json::to_string(&expected).expect("编码得出");
        assert_eq!(decode_result(&text).expect("读得回来"), expected);
        // 读不出来就报错，不兜底成一行空的
        for bad in ["", "[]", r#"{"employee_id":2}"#] {
            assert!(decode_result(bad).is_err(), "{bad:?} 应当读不出来");
        }
    }
}
