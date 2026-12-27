//! 工资规则与工资项目的用例（WP14）：列出每个参数的各版本和参考值，按"自某月起"保存一版、作废一版；工资项目的增改、停用
//! （二期开发方案 3.1.1、3.1.2、3.5、3.6；存储与服务分册 4.5）。
//!
//! 参数（规则）存在 `pay_rule` 表里，一个键多版、每版带生效月份（二期开发方案 2.4）：
//!
//! - **值只在领域层校验**（[`pay_rule::validate_rule`]）：键没登记过、比例超出范围、预扣率表的档不对……文字都是领域层的，
//!   这里不另写一句，界面原样显示在那一行下面；
//! - **同键同生效月份只留一版**（库里的唯一约束只算没作废的）：再保存是覆盖那一版的值和说明，不是另存一版；
//! - **作废只标 `voided`**（红线 2）：取值用的 [`pay_rule::effective`] 跳过作废的版本，作废最新的一版之后取值回到前一版；
//! - 日志不写值（二期开发方案 1.5 第 6 条，同一期改参数的做法是 `system.rs` 的 `set_parameter`）：只写
//!   "设置「固定工资比例」：自 2026-01 起"。
//!
//! 工资项目存在 `pay_item` 表里：
//!
//! - 预置的 25 个项目都是"程序依赖的"（`builtin`，二期开发方案 3.4）：不能停用；修改时编码、种类、来源、公式槽一律沿用库里的，
//!   提交上来的不同也不改（同一期 `save_dict_item` 沿用编码的做法）；名称、顺序、四个属性、取整方式、导出列、导出表头、说明
//!   都可以改（二期开发方案 3.1.1）；
//! - **新增项目的编码由服务层起**（二期开发方案 3.6，修订版；界面上没有编码一栏）：`custom_` 加三位流水号
//!   （[`codes::pay_item::CUSTOM_PREFIX`]，`custom_001`、`custom_002`……），取库里已有编码里这种样子的最大号加一，停用的项目
//!   也占号；带了编码的原样用，只能是小写字母、数字、下划线。**编码一经保存不再改**：它是 `amounts`、列设置、快照里认这一项
//!   用的键，改了它们就对不上；
//! - **带公式的项目不能停用、同一个公式只能有一个启用的项目**（库里的唯一约束 `pay_item_formula_unique`）：整月计算要求每个
//!   公式槽恰好有一个启用的项目（领域分册 2.10），否则应发工资、个税就有两种算法。公式槽被别的启用项目占着时报
//!   "这个公式已经由「××」在用"，不把数据库的话原样给人看；
//! - 四个属性的检查在领域层（[`check_item_attrs`]）：扣款项不能同时勾"计入应发"和"计入社保合计"。
//!
//! 这里的写用例都不针对某个工资月份，不受封账拦截：已封账月份的快照自包含，之后改参数、改项目都不影响它的复算，
//! 编辑中的月份再计算时才用新值（二期开发方案 2.6、2.7）。
//!
//! 每个写用例拆成两层（存储与服务分册 3.1）：`HrService` 上的外壳只开事务、读一次时钟；`_in` 主体在调用方的事务里做事，
//! 时间和操作人由调用方用 [`Actor`] 传进来、自己不读时钟（总纲 WP39），演示数据在自己的事务里直接调它，走的才是和服务层
//! 一模一样的写入路径。

use hr_domain::DomainError;
use hr_domain::Issues;
use hr_domain::civil::Date;
use hr_domain::clock;
use hr_domain::dates::YearMonth;
use hr_domain::model::ItemStatus;
use hr_domain::model::codes;
use hr_domain::pay_model::{
    PayItem, PayMonth, PayRule, PayRuleId, PaySource, TaxPeriod, check_item_attrs,
};
use hr_domain::pay_rule::{self, RuleScope};
use hr_storage::StorageError;
use hr_storage::repo;
use rusqlite::Transaction;

use crate::HrService;
use crate::error::AppError;
use crate::pay::audit_in;
use crate::pay::periods::Actor;
use crate::pay::view::PayRuleView;
use crate::service::{Context, check_dict};

// ---------- 常量 ----------

/// [`HrService::save_pay_item`] 被拒时（[`AppError::Issues`]）每一条问题的 `field`：表单上的名称一栏，
/// 界面据此把提示写到对应的输入框旁。下面几个同此。
pub const FIELD_NAME: &str = "name";
/// 类别一栏。
pub const FIELD_KIND: &str = "kind";
/// 公式一栏（数值来源和公式槽对不上、公式槽被别的启用项目占着）。
pub const FIELD_FORMULA: &str = "formula";
/// 状态（停用程序依赖的项目、带公式的项目）。
pub const FIELD_STATUS: &str = "status";

// ---------- 小件 ----------

/// 一份只有一条问题的校验结果。
fn one_issue(error: DomainError) -> AppError {
    let mut issues = Issues::new();
    issues.errors.push(error);
    AppError::Issues(issues)
}

/// 同一个键的各版按"新的在前"排：生效月份大的在前；生效月份相同（库里不该有）时编号大的在前，结果才是确定的。
fn newest_first(rules: &mut [PayRule]) {
    rules.sort_by(|left, right| {
        (right.effective_from, right.id).cmp(&(left.effective_from, left.id))
    });
}

/// 编码的写法：小写字母、数字、下划线，至少一个字符。它是程序里当键用的（`amounts`、列设置、快照里都按它找），
/// 大写字母、横线、空格这类写法存进去以后各处显示出来的都是怪样子，所以当场拦下。
fn is_well_formed_code(code: &str) -> bool {
    !code.is_empty()
        && code
            .bytes()
            .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'_')
}

/// `custom_007` 这样的编码里的 7；不是"前缀加数字"这个样子的（`fixed_wage`、`custom_abc`、`custom_`）是 `None`。
fn custom_serial(code: &str) -> Option<u32> {
    code.strip_prefix(codes::pay_item::CUSTOM_PREFIX)?
        .parse()
        .ok()
}

/// 自定义编码的流水号至少写几位（`custom_001`，二期开发方案 3.6）；超过三位数就按实际位数写。
const CUSTOM_SERIAL_WIDTH: usize = 3;

/// 下一个自定义项目的编码：库里已有编码里"前缀加数字"这种样子的最大号加一，一个都没有就从 001 起
/// （二期开发方案 3.6，存储与服务分册 4.5）。
///
/// 读的是**全部**项目，停用的也在内：停用的项目也占号，以后重新启用时编码才不会撞车。
fn next_custom_code(items: &[PayItem]) -> String {
    let next = items
        .iter()
        .filter_map(|item| custom_serial(&item.code))
        .max()
        .map_or(1, |serial| serial.saturating_add(1));
    format!(
        "{}{next:0width$}",
        codes::pay_item::CUSTOM_PREFIX,
        width = CUSTOM_SERIAL_WIDTH
    )
}

/// 写工资项目时数据库以"已经有一条一样的"拒绝。编码重复、同一个公式已有启用的项目这两种情形在 [`save_pay_item_in`] 里
/// 都先查过、说成了人话，走到这里只可能是读和写之间库被别处改了；这两样在数据库看来是同一种错误，分不出是哪一样，就都提一句。
fn explain_item_write_error(error: StorageError) -> AppError {
    if error.is_unique_violation() {
        return AppError::message(
            "这个编码或公式已经被别的项目占用，请关掉工资规则页面重新打开后再保存",
        );
    }
    AppError::Storage(error)
}

// ---------- 只读 ----------

/// 工资规则页面上每个参数一条（`pay_rules`，存储与服务分册 4.5）：按 [`pay_rule::RULES`] 的顺序；`current` 是按 `today`
/// 所在的月份、依这一类参数的归期取到的那一版（工资规则按工资月份，个税参数按税款所属期——二期开发方案 2.4）；
/// `versions` 没作废的新在前，`voided` 另列；`reference` 是领域层的参考值，没有参考值的键（发薪日两项、法定节假日）是 `None`。
///
/// 旧版程序（v0.1.0）按三个档位存的公积金上下限，给界面之前换成现在的写法（见 [`in_current_shape`]）；
/// 那时另有一版"本单位用哪一档"的记录，不再登记，这个清单里没有它，库里的记录原样留着。
pub(crate) fn pay_rule_views(today: Date, rules: &[PayRule]) -> Vec<PayRuleView> {
    pay_rule::RULES
        .iter()
        .map(|spec| {
            let mut own: Vec<PayRule> = rules
                .iter()
                .filter(|rule| rule.rule_key == spec.key)
                .cloned()
                .collect();
            let month = match spec.scope {
                RuleScope::PayMonth => PayMonth::of(today).0,
                RuleScope::TaxPeriod => TaxPeriod::of(today).0,
                // 社保参数按缴费月份取，缴费月份默认等于工资月份（二期方案 5.8）
                RuleScope::Contribution => PayMonth::of(today).0,
            };
            // effective 自己会跳过作废的版本
            let current_id = pay_rule::effective(&own, spec.key, month).map(|rule| rule.id);
            let mut current_is_legacy = false;
            if spec.key == pay_rule::keys::HPF_BOUNDS {
                for rule in &mut own {
                    // 现行的那一版按今天所在的月份定（和计算用的是同一个数），其余各版按自己生效的那个月
                    let as_of = if Some(rule.id) == current_id {
                        month
                    } else {
                        rule.effective_from
                    };
                    let legacy = in_current_shape(rule, rules, as_of);
                    current_is_legacy |= legacy && Some(rule.id) == current_id;
                }
            }
            let current = current_id.and_then(|id| own.iter().find(|rule| rule.id == id).cloned());
            let (mut versions, mut voided) = (Vec::new(), Vec::new());
            for rule in own {
                if rule.voided {
                    voided.push(rule);
                } else {
                    versions.push(rule);
                }
            }
            newest_first(&mut versions);
            newest_first(&mut voided);
            PayRuleView {
                key: spec.key.to_string(),
                label: spec.label.to_string(),
                description: spec.description.to_string(),
                scope: spec.scope.label(),
                reference: pay_rule::default_value(spec.key).map(str::to_string),
                current,
                current_is_legacy,
                versions,
                voided,
            }
        })
        .collect()
}

/// 把一版旧版程序（v0.1.0）按三个档位存的公积金上下限换成现在的写法：上限加本单位的一个下限，
/// 按哪一档看 `as_of` 那个月有效的 `social.hpf_district`（领域层 `social::hpf_bounds_in_month`）。
/// 库里的记录不动，只是这份给界面的副本换了写法；定不下来的（没有档位记录）原样留着，界面提示重新填写。
/// 现行的存法不动。返回这一版在库里是不是旧版的那一种。
fn in_current_shape(rule: &mut PayRule, rules: &[PayRule], as_of: YearMonth) -> bool {
    let key = pay_rule::keys::HPF_BOUNDS;
    match hr_domain::social::parse_social_hpf_bounds(key, rule.value_text.trim()) {
        Ok(hr_domain::social::HpfBoundsValue::Tiered(_)) => {
            if let Ok(Some(bounds)) = hr_domain::social::hpf_bounds_in_month(rules, rule, as_of) {
                rule.value_text = hr_domain::social::format_social_bounds(&bounds);
            }
            true
        }
        _ => false,
    }
}

// ---------- 用例的主体（在调用方的事务里；演示数据在自己的事务里直接调） ----------

/// 保存一版参数的主体（存储与服务分册 4.5 `save_pay_rule`）。
///
/// 校验的顺序：键登记过、值合规矩——都在领域层的 [`pay_rule::validate_rule`] 里查，文字也是它的，原样带出去
/// （[`AppError::Domain`]，`field` 是键）。通过之后：同一个键同一个生效月份已经有一版没作废的就改它的值和说明（覆盖），
/// 没有就新增一版。值和说明去掉首尾空白再存：校验认的是去过空白的那一份，存下去的也必须是它。
///
/// 日志（`parameter` / `pay_rule` / 键）："设置「固定工资比例」：自 2026-01 起"，不写值。
pub(crate) fn save_pay_rule_in(
    tx: &Transaction<'_>,
    actor: &Actor<'_>,
    key: &str,
    effective_from: YearMonth,
    value: &str,
    note: &str,
) -> Result<(), AppError> {
    let Actor { at, operator } = *actor;

    // 1. 键登记过、值合规矩（领域层）
    pay_rule::validate_rule(key, value)?;
    let spec = pay_rule::spec(key).ok_or_else(|| {
        AppError::message(format!(
            "程序的问题：刚校验过的参数「{key}」在登记清单里找不到了"
        ))
    })?;
    // 公积金上下限：旧版按三个档位存的那一种读得出来，但不再收新存的（文字也是领域层的）
    if key == pay_rule::keys::HPF_BOUNDS {
        hr_domain::social::check_new_hpf_bounds(pay_rule::keys::HPF_BOUNDS, value)?;
    }
    let value = value.trim();
    let note = note.trim();

    // 2. 同键同生效月份、没作废的已有：覆盖；否则新增
    let existing = repo::pay::pay_rules(tx)?
        .into_iter()
        .find(|rule| rule.rule_key == key && rule.effective_from == effective_from && !rule.voided);
    match existing {
        Some(mut rule) => {
            rule.value_text = value.to_string();
            rule.note = note.to_string();
            repo::pay::update_pay_rule(tx, &rule, at, operator)?;
        }
        None => {
            let mut rule = PayRule {
                id: PayRuleId(0),
                rule_key: key.to_string(),
                effective_from,
                value_text: value.to_string(),
                note: note.to_string(),
                voided: false,
            };
            // 上面刚查过没有同一版，这里只是把"已经有一条一样的"翻译出来，不把数据库的话原样给人看
            repo::pay::insert_pay_rule(tx, &mut rule, at, operator).map_err(|error| {
                if error.is_unique_violation() {
                    AppError::message(format!(
                        "「{}」自 {} 起已经有一版，请关掉历史版本对话框重新打开",
                        spec.label,
                        effective_from.display()
                    ))
                } else {
                    AppError::Storage(error)
                }
            })?;
        }
    }

    // 3. 日志（不写值）
    audit_in(
        tx,
        at,
        operator,
        codes::audit::PARAMETER,
        codes::entity::PAY_RULE,
        key,
        format!("设置「{}」：自 {} 起", spec.label, effective_from.display()),
    )
}

/// 作废一版参数的主体（存储与服务分册 4.5 `void_pay_rule`）：只标 `voided`，不删除（红线 2）。
/// 作废之后取值用的 [`pay_rule::effective`] 跳过它，取值回到前一版。
///
/// 校验的顺序：原因非空 → 这一版存在而且没作废。
/// 日志（`void` / `pay_rule` / 键）："作废「固定工资比例」自 2026-03 起的那一版；原因：…"。
pub(crate) fn void_pay_rule_in(
    tx: &Transaction<'_>,
    actor: &Actor<'_>,
    id: PayRuleId,
    reason: &str,
) -> Result<(), AppError> {
    let Actor { at, operator } = *actor;
    let reason = reason.trim();
    if reason.is_empty() {
        return Err(AppError::message(
            "作废工资规则的一版参数要填写原因，原因会记进操作日志",
        ));
    }
    let Some(target) = repo::pay::pay_rule(tx, id)? else {
        return Err(AppError::message(
            "要作废的这版参数在数据文件里找不到了，请关掉对话框重新打开",
        ));
    };
    if target.voided {
        return Err(AppError::message("这版参数已经作废"));
    }
    repo::pay::void_pay_rule(tx, id, at, operator)?;

    // 键没登记过（只可能是库被改过）：日志里就写键本身
    let label =
        pay_rule::spec(&target.rule_key).map_or(target.rule_key.as_str(), |spec| spec.label);
    audit_in(
        tx,
        at,
        operator,
        codes::audit::VOID,
        codes::entity::PAY_RULE,
        &target.rule_key,
        format!(
            "作废「{label}」自 {} 起的那一版；原因：{reason}",
            target.effective_from.display()
        ),
    )
}

/// 新增或修改一个工资项目的主体（存储与服务分册 4.5 `save_pay_item`）。`item.id` 是 0 就是新增，保存后编号（和起好的编码）
/// 回填；被拒时什么都不写，传进来的 `item` 也不变。返回是不是新增。
///
/// 校验的顺序（第 1、4、5、6、7 条报 [`AppError::Issues`]，界面按字段就地提示；第 2 条是一般性拒绝 [`AppError::Message`]，
/// 界面上没有编码一栏）：
/// 1. 名称非空（[`FIELD_NAME`]）；种类是「工资项目类别」字典里的编码（[`FIELD_KIND`]）；
/// 2. 编码：新增时带了编码的原样用，只能是小写字母、数字、下划线，写法不对被拒；留空由服务层起一个（[`next_custom_code`]）；
///    和已有的项目重复时报"这个编码已经被别的项目占用"。修改时编码一律沿用库里的；
/// 3. 修改程序依赖的项目（`builtin`）时，种类、来源、公式槽一律沿用库里的，提交上来的不同也不改；
///    新增的一律不是程序依赖的项目；
/// 4. 数值来源是"按公式算"的必须有一个公式槽，不是的必须没有（[`FIELD_FORMULA`]）；
/// 5. 四个属性的检查在领域层（[`check_item_attrs`]：扣款项不能同时勾"计入应发"和"计入社保合计"）；
/// 6. 停用（[`FIELD_STATUS`]）：程序依赖的项目 → "「固定工资」是程序要用到的项目，不能停用"；带公式的 → "带公式的项目不能停用"；
/// 7. 公式槽被别的**启用**项目占着（[`FIELD_FORMULA`]）："这个公式已经由「××」在用，同一个公式只能有一个启用的项目"
///    ——和库里的唯一约束是同一个条件，先在这里查是为了说得出是谁在用。
///
/// 导出列、导出表头原样存（导出时表头空着用名称，是导出用例的事）。日志（`dict_maintain` / `pay_item` / 编码）：
/// "新增工资项目「交通补贴」" / "修改工资项目「交通补贴」"，这次顺带停用或重新启用了的，后面注明。
pub(crate) fn save_pay_item_in(
    tx: &Transaction<'_>,
    ctx: &Context,
    actor: &Actor<'_>,
    item: &mut PayItem,
) -> Result<bool, AppError> {
    let Actor { at, operator } = *actor;

    // 修改：这一项要在库里（停用的也取得到）
    let stored = if item.id.0 == 0 {
        None
    } else {
        match repo::pay::pay_item(tx, item.id)? {
            None => {
                return Err(AppError::message(
                    "要修改的工资项目在数据文件里找不到了，请关掉对话框重新打开",
                ));
            }
            Some(stored) => Some(stored),
        }
    };
    // 全部项目，含停用的：查编码占没占、公式槽占没占、起流水号都要看它们
    let all = repo::pay::pay_items(tx)?;

    // 规范化：先造好要存的那一份，后面的校验和写入都查它，不查调用方传来的那一份。第 3 条（程序依赖的项目沿用库里的
    // 编码、种类、来源、公式槽）在这里做：后面的校验查的必须是最终要存下去的那一份
    let mut saved = item.clone();
    saved.name = item.name.trim().to_string();
    saved.note = item.note.trim().to_string();
    saved.export_column = item.export_column.trim().to_string();
    saved.export_header = item.export_header.trim().to_string();
    match &stored {
        Some(stored) => {
            saved.code = stored.code.clone();
            saved.builtin = stored.builtin;
            if stored.builtin {
                saved.kind = stored.kind;
                saved.source = stored.source;
                saved.formula = stored.formula;
            }
        }
        None => {
            // 新增的都不是程序依赖的项目（那一类只由预置数据写）；编码留空就起一个
            saved.builtin = false;
            let given = item.code.trim();
            saved.code = if given.is_empty() {
                next_custom_code(&all)
            } else {
                given.to_string()
            };
        }
    }

    // 1. 名称、种类
    let mut issues = Issues::new();
    if saved.name.is_empty() {
        issues.error(FIELD_NAME, "请填写工资项目的名称，它是工资表上这一列的列名");
    }
    check_dict(
        ctx,
        &mut issues,
        FIELD_KIND,
        codes::dict::PAY_ITEM_CATEGORY,
        Some(saved.kind.as_str()),
    );
    if !issues.errors.is_empty() {
        return Err(AppError::Issues(issues));
    }

    // 2. 编码（只有新增时才看：修改时沿用库里的）
    if stored.is_none() {
        if !is_well_formed_code(&saved.code) {
            return Err(AppError::message(format!(
                "编码「{}」只能由小写字母、数字和下划线组成（例如 {}001）；留空的话系统会自动起一个",
                item.code.trim(),
                codes::pay_item::CUSTOM_PREFIX
            )));
        }
        if all.iter().any(|other| other.code == saved.code) {
            return Err(AppError::message("这个编码已经被别的项目占用"));
        }
    }

    // 4. 数值来源和公式槽要对得上（程序依赖的项目沿用库里的，对得上；只有新增的和修改自定义项目时才可能不对）
    match saved.formula {
        Some(_) if saved.source != PaySource::Formula => {
            return Err(one_issue(DomainError::new(
                FIELD_FORMULA,
                format!(
                    "数值来源是「{}」的项目不能带公式；要按公式算，请把数值来源改成「按公式算」",
                    saved.source.label()
                ),
            )));
        }
        None if saved.source == PaySource::Formula => {
            return Err(one_issue(DomainError::new(
                FIELD_FORMULA,
                "数值来源是「按公式算」的项目必须有一个公式；不是按公式算的项目，请把数值来源改成别的",
            )));
        }
        Some(_) | None => {}
    }

    // 5. 四个属性的检查（领域层）
    if let Err(error) = check_item_attrs(&saved) {
        return Err(one_issue(error));
    }

    // 6. 停用
    if saved.status == ItemStatus::Inactive {
        if saved.builtin {
            return Err(one_issue(DomainError::new(
                FIELD_STATUS,
                format!("「{}」是程序要用到的项目，不能停用", saved.name),
            )));
        }
        if saved.formula.is_some() {
            return Err(one_issue(DomainError::new(
                FIELD_STATUS,
                "带公式的项目不能停用",
            )));
        }
    }

    // 7. 公式槽被别的启用项目占着（和库里的唯一约束同一个条件）
    if saved.status == ItemStatus::Active
        && let Some(formula) = saved.formula
        && let Some(holder) = all.iter().find(|other| {
            other.id != saved.id
                && other.status == ItemStatus::Active
                && other.formula == Some(formula)
        })
    {
        return Err(one_issue(DomainError::new(
            FIELD_FORMULA,
            format!(
                "这个公式已经由「{}」在用，同一个公式只能有一个启用的项目",
                holder.name
            ),
        )));
    }

    // 8. 写入
    let is_new = stored.is_none();
    let status_note = match (&stored, saved.status) {
        (Some(before), ItemStatus::Inactive) if before.status == ItemStatus::Active => "（停用）",
        (Some(before), ItemStatus::Active) if before.status == ItemStatus::Inactive => {
            "（重新启用）"
        }
        _ => "",
    };
    let written = if is_new {
        repo::pay::insert_pay_item(tx, &mut saved, at, operator)
    } else {
        repo::pay::update_pay_item(tx, &saved, at, operator)
    };
    written.map_err(explain_item_write_error)?;
    *item = saved;

    // 9. 日志
    audit_in(
        tx,
        at,
        operator,
        codes::audit::DICT_MAINTAIN,
        codes::entity::PAY_ITEM,
        &item.code,
        format!(
            "{}工资项目「{}」{status_note}",
            if is_new { "新增" } else { "修改" },
            item.name
        ),
    )?;
    Ok(is_new)
}

// ---------- 用例的外壳 ----------

impl HrService {
    /// 工资规则页面上每个参数的全部版本和参考值（只读）：按登记清单的顺序，每个键一条；现行的一版按"今天"所在的月份取。
    pub fn pay_rules(&self) -> Result<Vec<PayRuleView>, AppError> {
        self.read(|conn| {
            let ctx = Context::load(conn)?;
            Ok(pay_rule_views(ctx.today, &repo::pay::pay_rules(conn)?))
        })
    }

    /// 保存一版参数（"自某月起"）。值先过领域层的校验，不合法时不保存，文字是领域层的；同一个键同一个生效月份已经有一版
    /// 没作废的，就改那一版的值和说明（覆盖），否则新增一版。记日志，不写值。
    ///
    /// 不针对某个工资月份，不受封账拦截：已封账的月份不变，编辑中的月份再计算时才用新值。
    pub fn save_pay_rule(
        &self,
        key: &str,
        effective_from: YearMonth,
        value: &str,
        note: &str,
    ) -> Result<(), AppError> {
        self.transaction(|tx| {
            let now = clock::now_text();
            let actor = Actor {
                at: &now,
                operator: &self.operator,
            };
            save_pay_rule_in(tx, &actor, key, effective_from, value, note)
        })
    }

    /// 作废一版参数（要原因，记进操作日志）。只标作废、不删除；之后取值回到前一版。
    pub fn void_pay_rule(&self, id: PayRuleId, reason: &str) -> Result<(), AppError> {
        self.transaction(|tx| {
            let now = clock::now_text();
            let actor = Actor {
                at: &now,
                operator: &self.operator,
            };
            void_pay_rule_in(tx, &actor, id, reason)
        })
    }

    /// 全部工资项目（含停用的），按显示顺序。只读。
    pub fn pay_items(&self) -> Result<Vec<PayItem>, AppError> {
        self.read(|conn| Ok(repo::pay::pay_items(conn)?))
    }

    /// 新增或修改一个工资项目，返回是不是新增。`item.id` 是 0 就是新增，保存后编号回填；新增时编码留空由服务层起一个
    /// （`custom_` 加三位流水号），带了编码的原样用。程序依赖的预置项目不能停用，编码、种类、来源、公式不能改；
    /// 带公式的项目不能停用；同一个公式只能有一个启用的项目。被拒时什么都不写。
    ///
    /// 不针对某个工资月份，不受封账拦截。
    pub fn save_pay_item(&self, item: &mut PayItem) -> Result<bool, AppError> {
        self.transaction(|tx| {
            let ctx = Context::load(tx)?;
            let now = clock::now_text();
            let actor = Actor {
                at: &now,
                operator: &self.operator,
            };
            save_pay_item_in(tx, &ctx, &actor, item)
        })
    }
}

// ---------- 单元测试：不碰数据库的小件 ----------
//
// 这几个函数是纯函数，在集成测试（`tests/pay_rules.rs`）里只能隔着服务层看个大概，这里直接对它们测边界。数据全部编造。

#[cfg(test)]
mod tests {
    use super::*;
    use hr_domain::dates::YearMonth;
    use hr_domain::pay_model::PayItemId;
    use hr_domain::pay_rule::keys;

    fn ym(text: &str) -> YearMonth {
        YearMonth::parse(text).expect("测试月份有效")
    }

    fn day(text: &str) -> Date {
        hr_domain::dates::parse_day(text, "date").expect("测试日期有效")
    }

    /// 一版参数（编号、生效月份、是否作废）。
    fn rule(id: i64, key: &str, from: &str, value: &str, voided: bool) -> PayRule {
        PayRule {
            id: PayRuleId(id),
            rule_key: key.to_string(),
            effective_from: ym(from),
            value_text: value.to_string(),
            note: String::new(),
            voided,
        }
    }

    /// 一个只有编码和别的默认值的项目。
    fn item_with_code(id: i64, code: &str) -> PayItem {
        PayItem {
            id: PayItemId(id),
            code: code.to_string(),
            name: format!("测试项目{id}"),
            kind: hr_domain::pay_model::PayItemKind::Earning,
            source: PaySource::Manual,
            formula: None,
            in_gross: true,
            in_social_total: false,
            tax_attribute: hr_domain::pay_model::TaxAttribute::None,
            in_union_base: false,
            rounding: hr_domain::pay_model::Rounding::Cent,
            export_column: String::new(),
            export_header: String::new(),
            sort_order: 100 + id as u32,
            status: ItemStatus::Active,
            builtin: false,
            note: String::new(),
        }
    }

    /// 自定义编码的流水号：没有就从 001 起；取最大号加一（不看中间空着的号）；停用的、不是"前缀加数字"样子的各有各的对待。
    #[test]
    fn custom_codes_count_up_from_the_largest_one_in_the_library() {
        assert_eq!(next_custom_code(&[]), "custom_001");
        // 只有预置项目（编码不以前缀开头）：从 001 起
        let presets = [
            item_with_code(1, "fixed_wage"),
            item_with_code(2, "net_pay"),
        ];
        assert_eq!(next_custom_code(&presets), "custom_001");

        let mut stopped = item_with_code(3, "custom_007");
        stopped.status = ItemStatus::Inactive;
        let library = [
            item_with_code(1, "custom_002"),
            item_with_code(2, "custom_001"),
            stopped,
            item_with_code(4, "custom_abc"),
            item_with_code(5, "custom_"),
            item_with_code(6, "xcustom_009"),
            item_with_code(7, "fixed_wage"),
        ];
        // 停用的也占号；001、002 在、007 最大 → 008（不回头去补 003）；custom_abc 这些不算流水号
        assert_eq!(next_custom_code(&library), "custom_008");
        // 超过三位数就按实际位数写
        let big = [
            item_with_code(1, "custom_999"),
            item_with_code(2, "custom_1000"),
        ];
        assert_eq!(next_custom_code(&big), "custom_1001");
        assert_eq!(custom_serial("custom_0012"), Some(12));
        assert_eq!(custom_serial("custom_abc"), None);
        assert_eq!(custom_serial("custom_"), None);
        assert_eq!(custom_serial("fixed_wage"), None);
    }

    /// 编码的写法：只认小写字母、数字、下划线，不能是空的。
    #[test]
    fn a_code_only_takes_lowercase_letters_digits_and_underscores() {
        for good in ["a", "transport_allowance", "custom_001", "x1_y2"] {
            assert!(is_well_formed_code(good), "{good} 应当合格");
        }
        for bad in [
            "",
            "Transport",
            "transport-allowance",
            "交通补贴",
            "a b",
            "a.b",
            "a/b",
        ] {
            assert!(!is_well_formed_code(bad), "{bad} 不应当合格");
        }
    }

    /// 每个参数一条：按登记清单的顺序；现行的一版按各自的归期取；没作废的新在前，作废的另列；没有参考值的键 `reference` 是空的。
    #[test]
    fn rule_views_take_the_current_version_by_each_keys_own_month_kind() {
        let rules = [
            rule(1, keys::FIXED_RATIO, "2026-01", "0.30", false),
            rule(2, keys::FIXED_RATIO, "2026-06", "0.45", false),
            rule(3, keys::FIXED_RATIO, "2027-05", "0.50", true),
            rule(4, keys::BASIC_DEDUCTION, "2026-12", "4800.00", false),
            rule(5, keys::BASIC_DEDUCTION, "2027-01", "5000.00", false),
            // 没登记过的键不进清单
            rule(6, "pay.nope", "2026-01", "1", false),
        ];
        let views = pay_rule_views(day("2026-12-20"), &rules);
        let keys_in_order: Vec<&str> = views.iter().map(|view| view.key.as_str()).collect();
        assert_eq!(
            keys_in_order,
            pay_rule::RULES
                .iter()
                .map(|spec| spec.key)
                .collect::<Vec<_>>()
        );

        let view_of = |key: &str| {
            views
                .iter()
                .find(|view| view.key == key)
                .unwrap_or_else(|| panic!("清单里应当有 {key}"))
        };

        // 工资规则按工资月份：12 月工资表还在 2026 年，取 6 月那一版；生效月份在"今天"之后的不算，作废的不算
        let fixed = view_of(keys::FIXED_RATIO);
        assert_eq!(fixed.label, "固定工资比例");
        assert_eq!(fixed.scope, "工资月份");
        assert_eq!(fixed.reference.as_deref(), Some("0.40"));
        assert_eq!(
            fixed.current.as_ref().map(|rule| rule.id),
            Some(PayRuleId(2))
        );
        assert_eq!(
            fixed
                .versions
                .iter()
                .map(|rule| rule.effective_from)
                .collect::<Vec<_>>(),
            [ym("2026-06"), ym("2026-01")],
            "没作废的新在前"
        );
        assert_eq!(fixed.voided.len(), 1, "作废的另列");
        assert_eq!(fixed.voided[0].id, PayRuleId(3));

        // 个税参数按税款所属期：2026 年 12 月发出去的工资属于 2026-12 这一期，取 4800.00 那一版
        let deduction = view_of(keys::BASIC_DEDUCTION);
        assert_eq!(deduction.scope, "税款所属期");
        assert_eq!(
            deduction.current.as_ref().map(|rule| rule.id),
            Some(PayRuleId(4))
        );

        // 发薪日两项没有参考值、没有版本
        let pay_day = view_of(keys::PAY_DAY);
        assert_eq!(pay_day.reference, None);
        assert_eq!(pay_day.current, None);
        assert!(pay_day.versions.is_empty() && pay_day.voided.is_empty());
    }

    /// 数据库的"已经有一条一样的"换成一句人话，别的错误原样包着往上带。
    #[test]
    fn a_unique_violation_while_writing_an_item_is_explained() {
        let unique = StorageError::Sqlite(rusqlite::Error::SqliteFailure(
            rusqlite::ffi::Error::new(rusqlite::ffi::SQLITE_CONSTRAINT_UNIQUE),
            Some("UNIQUE constraint failed: pay_item.code".to_string()),
        ));
        assert!(matches!(
            explain_item_write_error(unique),
            AppError::Message(_)
        ));
        let other = StorageError::Sqlite(rusqlite::Error::InvalidQuery);
        assert!(matches!(
            explain_item_write_error(other),
            AppError::Storage(_)
        ));
    }
}
