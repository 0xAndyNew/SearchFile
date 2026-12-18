use crate::model::{ItemKind, SearchResult};
use crate::search::matcher::FuzzyScorer;
use crate::search::normalize::fold_vietnamese;

struct SysEntry {
    id: &'static str,
    title: &'static str,
    subtitle: &'static str,
    aliases: &'static str,
    requires_confirm: bool,
}

const COMMANDS: &[SysEntry] = &[
    SysEntry {
        id: "sys:lock",
        title: "Khóa máy (Lock)",
        subtitle: "Khóa phiên làm việc Windows ngay lập tức",
        aliases: "lock screen khoa may tinh",
        requires_confirm: false,
    },
    SysEntry {
        id: "sys:sleep",
        title: "Chế độ ngủ (Sleep)",
        subtitle: "Đưa máy tính vào trạng thái ngủ",
        aliases: "sleep suspend ngu",
        requires_confirm: false,
    },
    SysEntry {
        id: "sys:restart",
        title: "Khởi động lại (Restart)",
        subtitle: "Khởi động lại máy tính Windows",
        aliases: "restart reboot khoi dong lai",
        requires_confirm: true,
    },
    SysEntry {
        id: "sys:shutdown",
        title: "Tắt máy (Shutdown)",
        subtitle: "Tắt nguồn máy tính Windows",
        aliases: "shutdown power off tat may",
        requires_confirm: true,
    },
    SysEntry {
        id: "sys:recycle_bin",
        title: "Mở Thùng rác (Recycle Bin)",
        subtitle: "Mở thư mục Thùng rác trong Explorer",
        aliases: "recycle bin trash thung rac",
        requires_confirm: false,
    },
    SysEntry {
        id: "sys:empty_recycle_bin",
        title: "Dọn sạch Thùng rác",
        subtitle: "Xóa vĩnh viễn toàn bộ tệp trong Thùng rác",
        aliases: "empty recycle bin clear trash don sach xoa thung rac",
        requires_confirm: true,
    },
    SysEntry {
        id: "ms-settings:home",
        title: "Cài đặt Windows (Settings)",
        subtitle: "Mở Windows Settings",
        aliases: "settings cai dat windows",
        requires_confirm: false,
    },
    SysEntry {
        id: "ms-settings:network-wifi",
        title: "Cài đặt Wi-Fi",
        subtitle: "Quản lý kết nối mạng Wi-Fi",
        aliases: "wifi network mang khong day",
        requires_confirm: false,
    },
    SysEntry {
        id: "ms-settings:bluetooth",
        title: "Bluetooth & Thiết bị",
        subtitle: "Kết nối thiết bị Bluetooth",
        aliases: "bluetooth devices thiet bi",
        requires_confirm: false,
    },
    SysEntry {
        id: "ms-settings:display",
        title: "Cài đặt Màn hình (Display)",
        subtitle: "Độ phân giải, độ sáng, tỷ lệ hiển thị",
        aliases: "display screen monitor man hinh do sang",
        requires_confirm: false,
    },
    SysEntry {
        id: "ms-settings:sound",
        title: "Cài đặt Âm thanh (Sound)",
        subtitle: "Loa, micro, âm lượng",
        aliases: "sound audio volume loa am thanh mic",
        requires_confirm: false,
    },
    SysEntry {
        id: "ms-settings:appsfeatures",
        title: "Ứng dụng đã cài đặt (Apps)",
        subtitle: "Xem và gỡ cài đặt ứng dụng",
        aliases: "apps features installed uninstall ung dung go cai dat",
        requires_confirm: false,
    },
    SysEntry {
        id: "ms-settings:windowsupdate",
        title: "Windows Update",
        subtitle: "Kiểm tra bản cập nhật hệ điều hành",
        aliases: "update windows cap nhat",
        requires_confirm: false,
    },
    SysEntry {
        id: "ms-settings:powersleep",
        title: "Nguồn & Pin (Power & Battery)",
        subtitle: "Cấu hình tiết kiệm pin và hẹn giờ tắt màn hình",
        aliases: "power battery sleep pin nguon",
        requires_confirm: false,
    },
    SysEntry {
        id: "ms-settings:storagesense",
        title: "Bộ nhớ & Ổ đĩa (Storage)",
        subtitle: "Kiểm tra dung lượng ổ đĩa",
        aliases: "storage disk space bo nho o dia dung luong",
        requires_confirm: false,
    },
    SysEntry {
        id: "sys:taskmgr",
        title: "Task Manager",
        subtitle: "Trình quản lý tác vụ, CPU, RAM",
        aliases: "task manager cpu ram performance quan ly tac vu",
        requires_confirm: false,
    },
    SysEntry {
        id: "sys:control",
        title: "Control Panel",
        subtitle: "Bảng điều khiển Windows cổ điển",
        aliases: "control panel bang dieu khien",
        requires_confirm: false,
    },
    SysEntry {
        id: "sys:devmgmt",
        title: "Device Manager",
        subtitle: "Quản lý phần cứng & driver",
        aliases: "device manager driver phan cung",
        requires_confirm: false,
    },
    SysEntry {
        id: "sys:services",
        title: "Services (services.msc)",
        subtitle: "Quản lý các dịch vụ nền Windows",
        aliases: "services msc dich vu",
        requires_confirm: false,
    },
    SysEntry {
        id: "sys:env",
        title: "Biến môi trường (Environment Variables)",
        subtitle: "Mở System Properties nâng cao",
        aliases: "environment variables path bien moi truong",
        requires_confirm: false,
    },
    SysEntry {
        id: "sys:snip",
        title: "Chụp ảnh màn hình (Snipping Tool)",
        subtitle: "Mở công cụ chụp vùng màn hình Windows",
        aliases: "screenshot snip capture chup man hinh",
        requires_confirm: false,
    },
    SysEntry {
        id: "sys:cmd",
        title: "Command Prompt (CMD)",
        subtitle: "Mở cửa sổ dòng lệnh CMD",
        aliases: "cmd command prompt terminal",
        requires_confirm: false,
    },
    SysEntry {
        id: "sys:powershell",
        title: "Windows PowerShell",
        subtitle: "Mở cửa sổ PowerShell",
        aliases: "powershell ps terminal",
        requires_confirm: false,
    },
    SysEntry {
        id: "sys:explorer",
        title: "File Explorer",
        subtitle: "Mở trình quản lý tệp Windows",
        aliases: "explorer files this pc thu muc",
        requires_confirm: false,
    },
];

pub fn search(orig_query: &str, folded_query: &str, limit: usize) -> Vec<SearchResult> {
    let mut scorer = FuzzyScorer::new();
    let mut out = Vec::new();

    for entry in COMMANDS {
        let folded_title = fold_vietnamese(entry.title);
        let title_score = scorer.score_with_original(orig_query, folded_query, entry.title, &folded_title);
        let alias_score = entry
            .aliases
            .split_whitespace()
            .filter_map(|w| scorer.score_folded(folded_query, w))
            .max()
            .or_else(|| scorer.score_folded(folded_query, entry.aliases));

        let best = match (title_score, alias_score) {
            (Some(a), Some(b)) => Some(a.max(b - 100)),
            (Some(a), None) => Some(a),
            (None, Some(b)) => Some(b - 100),
            (None, None) => None,
        };

        if let Some(s) = best {
            out.push(SearchResult {
                id: entry.id.to_string(),
                kind: ItemKind::SystemCmd,
                title: entry.title.to_string(),
                subtitle: entry.subtitle.to_string(),
                target: entry.id.to_string(),
                snippet: None,
                score: s + ItemKind::SystemCmd.priority_boost(),
                size_bytes: None,
                modified_ts: None,
                is_uwp: false,
                requires_confirm: entry.requires_confirm,
            });
        }
    }

    out.sort_by(|a, b| b.score.cmp(&a.score));
    out.truncate(limit);
    out
}
