//! H4: shell strings in English (default) or Thai. Keyed by the English text, so a missing entry falls back to English.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum Lang { #[default] En, Th }

impl Lang {
    pub fn from_code(c: &str) -> Lang { if c == "th" { Lang::Th } else { Lang::En } }
    pub fn code(self) -> &'static str { match self { Lang::En => "en", Lang::Th => "th" } }
    /// The shell text for `en` in this language.
    pub fn t(self, en: &'static str) -> &'static str {
        if self == Lang::En { return en; }
        TH.iter().find(|(e, _)| *e == en).map_or(en, |(_, th)| th)
    }
}

/// English -> Thai. Short labels only; product words (gateway, bot) stay readable for Thai users.
const TH: &[(&str, &str)] = &[
    ("Rooms", "ห้องแชต"),
    ("New chat", "แชตใหม่"),
    ("New chat with", "แชตใหม่กับ"),
    ("Settings", "ตั้งค่า"),
    ("Search rooms", "ค้นหาห้อง"),
    ("Refresh", "รีเฟรช"),
    ("No rooms yet", "ยังไม่มีห้อง"),
    ("No match", "ไม่พบ"),
    ("Pick a room", "เลือกห้อง"),
    ("Message", "ข้อความ"),
    ("Send (Enter)", "ส่ง (Enter)"),
    ("Stop the running turn (Esc)", "หยุดงานที่กำลังทำ (Esc)"),
    ("Sign in", "เข้าสู่ระบบ"),
    ("Sign out", "ออกจากระบบ"),
    ("Light theme", "ธีมสว่าง"),
    ("Dark theme", "ธีมมืด"),
    ("Waiting for you (all chats)", "รอคุณอยู่ (ทุกแชต)"),
    ("Queued", "รอคิว"),
    ("Thinking", "ความคิด"),
    ("Command palette", "แผงคำสั่ง"),
    ("Type to find chats, pages and commands", "พิมพ์เพื่อหาแชต หน้า และคำสั่ง"),
    ("Start a conversation", "เริ่มคุยกันเลย"),
    ("Type / for commands", "พิมพ์ / เพื่อดูคำสั่ง"),
    ("Drop a file to attach it", "ลากไฟล์มาวางเพื่อแนบ"),
    ("Subagents", "ผู้ช่วยย่อย"),
    ("Language", "ภาษา"),
    ("High contrast", "คอนทราสต์สูง"),
    ("Show thinking", "แสดงความคิดของบอต"),
    ("Show tool rows", "แสดงแถวเครื่องมือ"),
    ("Reopen the last chat at start", "เปิดแชตล่าสุดเมื่อเริ่มโปรแกรม"),
    ("Saved gateways", "เกตเวย์ที่บันทึกไว้"),
    ("Group", "จัดกลุ่ม"),
    ("Hide chat", "ซ่อนแชต"),
    ("Branch chat", "แยกแชต"),
    ("Compress context", "บีบอัดบริบท"),
    ("Park draft", "พักร่าง"),
];

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn english_default_thai_lookup_and_fallback() {
        assert_eq!(Lang::from_code("xx"), Lang::En);
        assert_eq!(Lang::En.t("Rooms"), "Rooms");
        assert_eq!(Lang::Th.t("Rooms"), "ห้องแชต");
        assert_eq!(Lang::Th.t("Not in the table"), "Not in the table");
        assert_eq!(Lang::from_code(Lang::Th.code()), Lang::Th);
        let mut seen = std::collections::HashSet::new();
        assert!(TH.iter().all(|(e, th)| seen.insert(*e) && !th.is_empty()), "one entry per English text");
    }
}
