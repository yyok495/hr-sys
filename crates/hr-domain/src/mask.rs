//! 敏感信息的掩码：身份证号、电话、地址默认不显示全。
//!
//! 规矩来自设计方案第 9 节：身份证号默认只显示前 6 位和后 4 位，电话只显示后 4 位；
//! 保留几位是系统参数（掩码规则），由使用者调整。按字符处理，不按字节。
//! 银行卡号（工资卡、代发账户）保留后几位也是掩码规则的一项，工资发放相关界面用。

/// 掩码规则：各保留头尾多少个字符。
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
// 容器级 `#[serde(default)]`：老库里存的规则 JSON 没有后加的字段（如 `card_tail`）时，
// 从 `Default::default()` 取值。不用字段级 `#[serde(default)]`——那是按字段类型的默认值
// （`usize` 是 0）补，而不是按这里定的默认值补。
#[serde(default, deny_unknown_fields)]
pub struct MaskRules {
    /// 身份证号保留的前几位。
    pub id_head: usize,
    /// 身份证号保留的后几位。
    pub id_tail: usize,
    /// 电话保留的后几位。
    pub phone_tail: usize,
    /// 地址保留的前几位。
    pub address_head: usize,
    /// 银行卡号保留的后几位（工资卡、代发账户）。
    pub card_tail: usize,
}

impl Default for MaskRules {
    fn default() -> Self {
        Self {
            id_head: 6,
            id_tail: 4,
            phone_tail: 4,
            address_head: 6,
            card_tail: 4,
        }
    }
}

/// 把中间的字符换成 `*`，只留头尾。文本很短时只留最后 1 个字符，免得整个露出来。
pub fn mask_middle(text: &str, keep_head: usize, keep_tail: usize) -> String {
    let chars: Vec<char> = text.chars().collect();
    let len = chars.len();
    if len == 0 {
        return String::new();
    }
    if len <= keep_head + keep_tail + 1 {
        return format!("{}{}", "*".repeat(len.saturating_sub(1)), chars[len - 1]);
    }
    let head: String = chars[..keep_head].iter().collect();
    let tail: String = chars[len - keep_tail..].iter().collect();
    format!("{head}{}{tail}", "*".repeat(len - keep_head - keep_tail))
}

impl MaskRules {
    /// 掩身份证号（或其他证件号）。
    pub fn mask_id(&self, id_number: &str) -> String {
        mask_middle(id_number, self.id_head, self.id_tail)
    }

    /// 掩电话号码。
    pub fn mask_phone(&self, phone: &str) -> String {
        mask_middle(phone, 0, self.phone_tail)
    }

    /// 掩银行卡号：只留末尾几位（[`Self::card_tail`]），卡号开头一律不显示。
    /// 卡号里常带空格或分隔符，先去掉空白字符再掩（交付分册 2.2 对 WP36 的补充期望）。
    pub fn mask_card(&self, card: &str) -> String {
        let compact: String = card.chars().filter(|c| !c.is_whitespace()).collect();
        mask_middle(&compact, 0, self.card_tail)
    }

    /// 掩地址：只留开头几位。
    pub fn mask_address(&self, address: &str) -> String {
        mask_middle(address, self.address_head, 0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn id_numbers_keep_head_and_tail() {
        let rules = MaskRules::default();
        assert_eq!(rules.mask_id("320102198804120018"), "320102********0018");
        assert_eq!(
            rules.mask_id("3201**********0018"),
            "3201**********0018",
            "掩过的不变"
        );
        assert_eq!(rules.mask_id(""), "");
    }

    #[test]
    fn phones_and_addresses_keep_the_documented_parts() {
        let rules = MaskRules::default();
        assert_eq!(rules.mask_phone("13800001111"), "*******1111");
        assert_eq!(rules.mask_phone("111"), "**1", "太短时只留最后一位");
        assert_eq!(
            rules.mask_address("某市某区示例路 11 号"),
            "某市某区示例******"
        );
    }

    #[test]
    fn bank_cards_keep_the_documented_tail() {
        let rules = MaskRules::default();
        assert_eq!(
            rules.mask_card("0000000000001234"),
            "************1234",
            "默认保留后 4 位"
        );
        // 卡号里带空格：去掉空白字符再掩，星号的个数按去掉之后的长度算
        assert_eq!(rules.mask_card("0000 0000 0000 1234"), "************1234");
        // 掩过的再掩不变（和 mask_middle 一致）
        let masked = rules.mask_card("0000000000001234");
        assert_eq!(rules.mask_card(&masked), masked, "掩过的再掩不变");
        assert_eq!(rules.mask_card(""), "");
        // 太短的号只留最后一位，免得整段露出来
        assert_eq!(rules.mask_card("123"), "**3");
    }

    #[test]
    fn old_json_without_card_tail_reads_the_default() {
        // 老库里存的掩码规则没有 card_tail 这一项，读出来按默认值（保留后 4 位）
        let rules: MaskRules =
            serde_json::from_str(r#"{"id_head":6,"id_tail":4,"phone_tail":4,"address_head":6}"#)
                .expect("老格式的规则要能读出来");
        assert_eq!(rules.card_tail, 4);
        // 不认识的键仍然要被拒绝，不能悄悄按默认值存进去
        assert!(serde_json::from_str::<MaskRules>(r#"{"card_tail_x":4}"#).is_err());
    }

    #[test]
    fn rules_can_be_changed_by_the_user() {
        let rules = MaskRules {
            id_head: 0,
            id_tail: 0,
            phone_tail: 2,
            address_head: 0,
            card_tail: 6,
        };
        assert_eq!(rules.mask_id("320102198804120018"), "******************");
        assert_eq!(
            rules.mask_phone("13800001111"),
            "*********11",
            "只留最后两位"
        );
        assert_eq!(
            rules.mask_card("0000000000001234"),
            "**********001234",
            "银行卡号只留最后六位"
        );
    }

    #[test]
    fn masking_counts_characters_not_bytes() {
        assert_eq!(mask_middle("北京市朝阳区示例路", 3, 2), "北京市****例路");
    }
}
