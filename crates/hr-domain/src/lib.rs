//! HR_SYS 领域层：与界面、数据库无关的纯逻辑。
//!
//! 这里的每个计算（身份证校验、年龄和工龄、合同到期、状态流转、名册口径、金额换算、
//! 导入时的文本解析）都是纯函数并配有单元测试。规则里可配置的部分（提醒天数、工龄截止规则、
//! 流转表、名册口径、掩码规则）由调用方从系统参数或数据字典里读出来传进来，不写死在这里。
//!
//! 业务口径以 `docs/phase1-design.md` 第 10 节为准：使用者 2026-12-19 确认第 1–14 项按建议处理，
//! 状态流转按 [`status_flow::default_transitions`] 列出的那张表。
//!
//! 依赖方向（规范第 2 节）：本 crate 不引用任何上层 crate。

pub mod clock;
pub mod contract;
pub mod dates;
pub mod employee;
pub mod employment;
pub mod error;
pub mod id_card;
pub mod import_map;
pub mod mask;
pub mod model;
pub mod money;
pub mod params;
pub mod pay_model;
pub mod pay_rule;
pub mod payroll;
pub mod payroll_run;
pub mod report;
pub mod retirement;
pub mod roster;
pub mod snapshot;
pub mod social;
pub mod status_flow;
pub mod tax;
pub mod tenure;
pub mod text_split;

pub use error::{DomainError, Issues};
pub use jiff::civil;
