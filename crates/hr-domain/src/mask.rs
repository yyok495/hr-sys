//! 敏感信息的掩码：身份证号、电话、地址默认不显示全。
//!
//! 规矩来自设计方案第 9 节：身份证号默认只显示前 6 位和后 4 位，电话只显示后 4 位；
//! 保留几位是系统参数（掩码规则），由使用者调整。按字符处理，不按字节。

/// 掩码规则：各保留头尾多少个字符。
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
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
}

impl Default for MaskRules {
    fn default() -> Self {
        Self {
            id_head: 6,
            id_tail: 4,
            phone_tail: 4,
            address_head: 6,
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
    fn rules_can_be_changed_by_the_user() {
        let rules = MaskRules {
            id_head: 0,
            id_tail: 0,
            phone_tail: 2,
            address_head: 0,
        };
        assert_eq!(rules.mask_id("320102198804120018"), "******************");
        assert_eq!(
            rules.mask_phone("13800001111"),
            "*********11",
            "只留最后两位"
        );
    }

    #[test]
    fn masking_counts_characters_not_bytes() {
        assert_eq!(mask_middle("北京市朝阳区示例路", 3, 2), "北京市****例路");
    }
}
