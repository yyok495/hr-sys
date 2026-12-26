//! 历史对账工具的输入结构与命令行解析（WP40；交付分册 5.2.2）。
//!
//! 命令行的写法（`=` 后面的月份必须给，文件名随意）：
//!
//! ```text
//! reconcile <输出目录> <工资表.xlsx>=<YYYY-MM>[:<税款所属期 YYYY-MM>] …
//!           [--deductions <扣除与期初数的表>] [--name-map <姓名–工号对照表>] [--agent-tax <扣缴申报表>]
//! ```
//!
//! 解析只管把文字变成结构（[`ReconcileInput`]），月份重复、缺月、税款所属期的先后这些
//! 输入之间的检查在 [`super::engine`] 的 `run` 里做：它同样要面向不走命令行的调用方（自动测试）。

use std::path::{Path, PathBuf};

use hr_domain::pay_model::{PayMonth, TaxPeriod};

/// 一次对账的全部输入。`sheets` 是各月的历史工资表（顺序随意，引擎按工资月份从早到晚处理）；
/// 三个可选输入对应交付分册 5.2.1 的 ①②③。
#[derive(Debug, Clone)]
pub struct ReconcileInput {
    /// 报告和临时库放哪个目录（仓库外；目录不存在时由引擎创建）。
    pub output_dir: PathBuf,
    /// 各月的历史工资表。
    pub sheets: Vec<SheetInput>,
    /// ① 扣除与期初数的表（没有它 R 列只能报"个税断链"）。
    pub deductions: Option<PathBuf>,
    /// ② 姓名–工号对照表（没有它各份文件都按姓名认人）。
    pub name_map: Option<PathBuf>,
    /// ③ 扣缴申报表。现行表头文字没有样例可核对（交付分册 5.2.2 的问题 24），
    /// 本版不支持：带了它引擎直接报错停下。
    pub agent_tax: Option<PathBuf>,
}

/// 一份历史工资表：文件、它对应的工资月份、当时实际申报的税款所属期（可以不给）。
#[derive(Debug, Clone)]
pub struct SheetInput {
    /// 历史工资表的 Excel 文件。
    pub path: PathBuf,
    /// 工资月份（发的是哪个月的工资，不是几月发的）。
    pub month: PayMonth,
    /// 税款所属期。提前发、补发、扣缴端归期特殊时由命令行写明；不给时按发薪规则带出
    /// （规则里没有发薪日时计划发放日期取工资月份下一个月的 1 日）。
    pub tax_period: Option<TaxPeriod>,
}

/// 一份工资表参数解析后的样子，供报错时说清是哪一份。
fn parse_sheet_arg(text: &str) -> Result<SheetInput, String> {
    let (file, months) = text
        .rsplit_once('=')
        .ok_or_else(|| format!("参数「{text}」里没有 = ：工资表要写成 文件=工资月份 的样子"))?;
    if file.is_empty() {
        return Err(format!("参数「{text}」里文件名是空的"));
    }
    let (month_text, tax_text) = months.split_once(':').unwrap_or((months, ""));
    let month = PayMonth::parse(month_text.trim()).ok_or_else(|| {
        format!(
            "参数「{text}」里的工资月份「{month_text}」认不出来，要写成 YYYY-MM（例如 2025-12）"
        )
    })?;
    let tax_period = match tax_text.trim() {
        "" => None,
        tax => Some(TaxPeriod::parse(tax).ok_or_else(|| {
            format!("参数「{text}」里的税款所属期「{tax}」认不出来，要写成 YYYY-MM（例如 2026-01）")
        })?),
    };
    Ok(SheetInput {
        path: PathBuf::from(file.trim()),
        month,
        tax_period,
    })
}

/// 命令行开关的名字：① 的。
pub const FLAG_DEDUCTIONS: &str = "--deductions";
/// 命令行开关的名字：② 的。
pub const FLAG_NAME_MAP: &str = "--name-map";
/// 命令行开关的名字：③ 的。
pub const FLAG_AGENT_TAX: &str = "--agent-tax";

/// 把命令行参数解析成 [`ReconcileInput`]。出错时的话直接可以显示给使用者。
pub fn parse_args(argv: &[String]) -> Result<ReconcileInput, String> {
    let mut output_dir: Option<PathBuf> = None;
    let mut sheets: Vec<SheetInput> = Vec::new();
    let mut deductions: Option<PathBuf> = None;
    let mut name_map: Option<PathBuf> = None;
    let mut agent_tax: Option<PathBuf> = None;

    // 开关后面的一个词是它的文件；其余按顺序：第一个是输出目录，其余是 文件=月份[:月份]
    let mut index = 0;
    while index < argv.len() {
        let arg = argv[index].as_str();
        let (flag, slot): (&str, &mut Option<PathBuf>) = match arg {
            FLAG_DEDUCTIONS => (FLAG_DEDUCTIONS, &mut deductions),
            FLAG_NAME_MAP => (FLAG_NAME_MAP, &mut name_map),
            FLAG_AGENT_TAX => (FLAG_AGENT_TAX, &mut agent_tax),
            _ => {
                if let Some(rest) = arg.strip_prefix("--") {
                    return Err(format!(
                        "不认识的开关「--{rest}」；能用的只有 {FLAG_DEDUCTIONS}、{FLAG_NAME_MAP}、{FLAG_AGENT_TAX}"
                    ));
                }
                if output_dir.is_none() {
                    output_dir = Some(PathBuf::from(arg.trim()));
                } else {
                    sheets.push(parse_sheet_arg(arg)?);
                }
                index += 1;
                continue;
            }
        };
        let Some(value) = argv.get(index + 1) else {
            return Err(format!("开关「{flag}」后面要跟一个文件路径"));
        };
        if slot.is_some() {
            return Err(format!("开关「{flag}」给了两次，一次对一个文件"));
        }
        *slot = Some(PathBuf::from(value.trim()));
        index += 2;
    }

    let output_dir = output_dir
        .ok_or_else(|| "第一个参数是输出目录（报告和临时库放那里），没有找到".to_string())?;
    if sheets.is_empty() {
        return Err(
            "至少要给一份历史工资表，写成 文件=工资月份 的样子（例如 \"12月工资.xlsx\"=2025-12）"
                .to_string(),
        );
    }
    Ok(ReconcileInput {
        output_dir,
        sheets,
        deductions,
        name_map,
        agent_tax,
    })
}

/// 程序自己打印的用法说明（给人看的）。
pub fn usage() -> String {
    format!(
        "用法：cargo run -p hr-app --example reconcile -- <输出目录> <工资表.xlsx>=<工资月份 YYYY-MM>[:<税款所属期 YYYY-MM>] … \
         [{FLAG_DEDUCTIONS} <扣除与期初数的表>] [{FLAG_NAME_MAP} <姓名–工号对照表>] [{FLAG_AGENT_TAX} <扣缴申报表>]\n\
         例：cargo run -p hr-app --example reconcile -- \"D:\\对账\\出\" \"D:\\对账\\入\\12月工资.xlsx\"=2025-12 \
         \"D:\\对账\\入\\1月工资.xlsx\"=2026-01:2026-01 {FLAG_DEDUCTIONS} \"D:\\对账\\入\\扣除与期初数.xlsx\" \
         {FLAG_NAME_MAP} \"D:\\对账\\入\\名册.xlsx\""
    )
}

/// 临时库的目录名（建在输出目录下，交付分册 5.2.1 第 6 条）。
pub const TEMP_DB_DIR: &str = "reconcile-temp";

/// 判断一段文字是不是"合计"之类的行：历史工资表可能带合计行（现行表有没有合计行尚未核实，
/// 交付分册 5.2.1），遇到时跳过，不当成一个人。
pub fn is_total_row(name: &str) -> bool {
    let cleaned = name.replace(' ', "");
    cleaned.contains("合计") || cleaned.contains("总计") || cleaned.contains("小计")
}

/// 输出目录准备：不存在就建。`创建输出目录失败（路径）：原因` 这样的话。
pub fn ensure_output_dir(dir: &Path) -> Result<(), String> {
    if dir.is_dir() {
        return Ok(());
    }
    if dir.exists() {
        return Err(format!(
            "输出目录（{}）不是文件夹，请换一个目录",
            dir.display()
        ));
    }
    std::fs::create_dir_all(dir)
        .map_err(|error| format!("建不了输出目录（{}）：{error}", dir.display()))
}
