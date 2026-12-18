# SearchFile

[![Version](https://img.shields.io/badge/version-v0.1.0-blue.svg)](https://github.com/0xAndyNew/SearchFile/releases/latest)
[![Platform](https://img.shields.io/badge/platform-Windows%2010%20%7C%2011%20(x64)-0078D6.svg)](https://github.com/0xAndyNew/SearchFile/releases/latest)
[![Rust](https://img.shields.io/badge/rust-100%25%20Pure%20Rust-orange.svg)](https://www.rust-lang.org/)
[![License: MIT](https://img.shields.io/badge/license-MIT-green.svg)](LICENSE)

Ứng dụng tìm kiếm tức thì kiểu **macOS Spotlight / Windows PowerToys Run** dành cho Windows 10/11, viết **100% bằng Rust thuần** (`eframe`/`egui` + `tantivy` + `windows-service`).

Đóng gói trong **duy nhất 1 file `SearchFile.exe` tự cài đặt (~15.5 MB)** — không cần script đi kèm, không cần DLL ngoài, chạy ngầm như một **Windows Service** thật và tự khởi động cùng Windows.

---

## Tải về & Cài đặt (1 chạm)

👉 Tải file **`SearchFile.exe`** mới nhất tại **[GitHub Releases](https://github.com/0xAndyNew/SearchFile/releases/latest)**.

1. Nhấn đúp (double-click) **`SearchFile.exe`**.
2. Bấm **`Cài đặt SearchFile (1 chạm)`** và chọn **Yes** ở hộp thoại UAC *(chỉ hỏi 1 lần duy nhất lúc cài)*.
3. Trình cài đặt tích hợp sẵn sẽ tự động:
   - Copy vào `C:\Program Files\SearchFile\SearchFile.exe`.
   - Đăng ký & khởi chạy **Windows Service** (`SearchFile Indexing Service`, `Automatic`, tự khởi động lại sau 5s/15s/60s nếu gặp sự cố).
   - Bật tự khởi động **UI Agent** ngầm cho toàn máy khi đăng nhập Windows *(không hiện UAC về sau)*.
   - Tạo shortcut trong **Start Menu** và đăng ký gỡ cài đặt trong **Windows Settings → Apps → Installed apps**.
4. Sau khi cài xong, nhấn **`Ctrl + Space`** bất kỳ lúc nào để tìm kiếm ngay!

> **Cập nhật phiên bản mới:** Tải `SearchFile.exe` mới → nhấn đúp → chọn **`Cập nhật / Cài đặt lại SearchFile`** (dữ liệu chỉ mục tại `C:\ProgramData\SearchFile` được giữ nguyên).
>
> **Chạy thử không cần cài:** Chọn **`Chạy thử không cần cài đặt`** (hoặc chạy `SearchFile.exe --standalone`).
>
> **Gỡ cài đặt:** Vào **Windows Settings → Apps → Installed apps → SearchFile → Uninstall** hoặc nhấn đúp lại `SearchFile.exe` → **`Gỡ cài đặt`**.

---

## Tính năng nổi bật

- **Tìm kiếm toàn diện mọi thông tin trên máy tính**:
  - **File & thư mục** trên toàn bộ ổ đĩa cố định (`C:\`, `D:\`) và USB — quét đa luồng (`ignore`), lưu cache nén `lz4_flex` khởi động lại < 1 giây, tự cập nhật thời gian thực (`notify` / `ReadDirectoryChangesW`).
  - **Nội dung bên trong file** — full-text search engine **`tantivy`** thuần Rust, hỗ trợ text/mã nguồn, **Office** (`.docx`, `.xlsx`, `.pptx`) và **`.pdf`** (mặc định quét `Documents`, `Desktop`, `Downloads`, `D:\`, giới hạn `10 MB/file`, tùy chỉnh được).
  - **Ứng dụng đã cài đặt** — Start Menu, Desktop (`.lnk`, `.exe`, `.url`, `.appref-ms`) và ứng dụng **Microsoft Store / UWP**.
  - **Bookmark trình duyệt** — hỗ trợ nhóm Chromium (**Chrome, Edge, Brave, Cốc Cốc**), đọc tất cả profile.
  - **Lịch sử Clipboard** — tự động ghi nhận văn bản real-time (`AddClipboardFormatListener`), mặc định lưu 100 mục, có tùy chọn tạm dừng / xóa sạch.
  - **Máy tính & đổi đơn vị trực tiếp** (`fend-core`) — ví dụ `(15 + 25) * 3`, `20% of 500`, `10 km to miles`, `0xff to decimal` (nhấn `Enter` để copy kết quả).
  - **Lệnh hệ thống & Windows Settings** — hỗ trợ song ngữ Việt/Anh (`khoa may`, `ngu`, `tat may`, `khoi dong lai`, `wifi`, `bluetooth`, `display`, `sound`, `task manager`, `services`, `recycle bin`...).
  - **Mở URL & tìm kiếm web** — tự nhận diện URL hoặc fallback tìm trên Google / Bing / DuckDuckGo.
- **Trải nghiệm tiếng Việt & thông minh**:
  - Font **Segoe UI** gốc Windows sắc nét.
  - Tìm kiếm **tiếng Việt không dấu** (ví dụ gõ `bao cao` khớp `Báo cáo Q4.docx`, `khoa may` khớp `Khóa máy`).
  - **Học thói quen (Frecency)**: các ứng dụng/file hay mở tự động ưu tiên lên đầu.
- **Giao diện tối giản chuẩn Windows 11 (giống PowerToys Run)**:
  - Khi chưa gõ: chỉ hiện đúng 1 thanh tìm kiếm gọn gàng (`660 × 56 px`), ẩn khỏi Taskbar/Alt+Tab, bo góc native Windows 11 (`DWMWCP_ROUND`).
  - **Icon thật của Windows** trích xuất bất đồng bộ từ Windows Shell (`IShellItemImageFactory` + `SHGetFileInfoW`) cho mọi ứng dụng (kể cả Store/UWP), file và thư mục.
  - Hiệu ứng **fade-in mượt 95 ms**, co giãn chiều cao danh sách mượt, animation thanh xanh chọn dòng, debounce 25 ms khi gõ nhanh.
  - **Mỗi lần mở là tìm mới** (tự xóa sạch từ khóa/kết quả cũ).
  - **Click chuột bất kỳ đâu bên ngoài là tự đóng ngay**.
  - Tự động theo **giao diện Sáng / Tối** của Windows (hoặc chọn thủ công trong Cài đặt).
- **Tùy chỉnh phím tắt linh hoạt**:
  - Đổi **`Phím tắt mở nhanh`** (mặc định `Ctrl + Space`) áp dụng tức thì không cần khởi động lại, có cảnh báo nếu trùng app khác.
  - Đổi **`Phím tắt mở Cài đặt`** (mặc định `Ctrl + ,`), tự kiểm tra chống trùng nhau.

---

## Phím tắt & Tiền tố lọc nhanh

### Phím tắt

| Phím tắt | Thao tác |
| :--- | :--- |
| `Ctrl + Space` | Mở / ẩn thanh tìm kiếm *(đổi được trong Cài đặt)* |
| `↑` / `↓` *(hoặc `Ctrl+P` / `Ctrl+N`)* | Di chuyển chọn kết quả |
| `Enter` | Mở mục đang chọn *(hoặc sao chép kết quả máy tính / clipboard)* |
| `Ctrl + Enter` | Mở thư mục chứa file trong File Explorer |
| `Alt + C` | Sao chép đường dẫn / nội dung |
| `Alt + Enter` | Mở hộp thoại Properties của file |
| `Ctrl + ,` | Mở Cài đặt *(đổi được trong Cài đặt; hoặc rê chuột góc phải thanh tìm kiếm bấm `⚙` / chuột phải icon Tray)* |
| `Esc` | Xóa truy vấn hoặc đóng thanh tìm kiếm |

### Tiền tố lọc nhanh

| Tiền tố | Phạm vi |
| :--- | :--- |
| *(không)* | Tìm tất cả |
| `f:` | Chỉ file & thư mục |
| `in:` | Chỉ nội dung bên trong file |
| `app:` | Chỉ ứng dụng |
| `bm:` | Chỉ bookmark trình duyệt |
| `cb:` | Chỉ lịch sử clipboard |
| `>` hoặc `sys:` | Chỉ lệnh hệ thống & Windows Settings |
| `g:` | Tìm nhanh trên web |

---

## Kiến trúc hệ thống

Vì cơ chế **Session 0 Isolation** của Windows, `SearchFile.exe` đóng gói 1 binary duy nhất chạy 2 chế độ:

```mermaid
flowchart LR
    subgraph S0["Windows Session 0 (LocalSystem Service)"]
        SVC["SearchFile.exe --service"]
        FI["FileIndex (ignore + notify + lz4)"]
        CI["ContentIndex (tantivy)"]
        PIPE["Named Pipe: \\\\.\\pipe\\SearchFileSvc"]
        SVC --- FI
        SVC --- CI
        SVC --- PIPE
    end

    subgraph US["Phiên người dùng (Standard User)"]
        UI["SearchFile.exe --minimized (UI Agent)"]
        HOT["Ctrl+Space / Tray / Clipboard"]
        LOCAL["Apps / Bookmarks / Calc / System"]
        SHELL["Mở file & app (quyền User)"]
        HOT --> UI
        UI --- LOCAL
        UI --> SHELL
    end

    UI <-->|"Length-prefixed JSON IPC"| PIPE
```

### Bảo mật & Phân quyền
- Named Pipe gắn cờ `PIPE_REJECT_REMOTE_CLIENTS` (chặn truy cập từ mạng) và SDDL `D:(A;;GA;;;SY)(A;;GA;;;BA)(A;;GRGW;;;AU)`.
- Service tự lọc bỏ đường dẫn thuộc `C:\Users\<tài_khoản_khác>` (trừ `Public` / `Default`) khi trả kết quả trên máy dùng chung.
- Mọi thao tác mở file/ứng dụng đều do **UI Agent** thực thi dưới quyền **user thường** (không bao giờ chạy nâng quyền `SYSTEM`).
- Tích hợp sẵn Windows Application Manifest (`asInvoker`, tương thích Windows 7–11, `PerMonitorV2` DPI, `longPathAware`).

### Tham số dòng lệnh (CLI)

| Cờ | Mô tả |
| :--- | :--- |
| *(không cờ, chạy từ ngoài `Program Files`)* | Mở cửa sổ cài đặt / cập nhật / gỡ cài đặt 1 chạm |
| *(không cờ, chạy từ `Program Files`)* | Mở UI Agent (hoặc đánh thức instance đang chạy) |
| `--service` | Chạy chế độ Windows Service (do SCM gọi) |
| `--minimized` | Chạy UI Agent ẩn vào System Tray (do Windows Startup gọi) |
| `--standalone` | Chạy độc lập không cần cài Service |
| `--install` / `--uninstall` | Cài đặt / gỡ cài đặt trực tiếp (tự hỏi UAC) |

### Vị trí lưu trữ dữ liệu
- **Chế độ Service**: `C:\ProgramData\SearchFile\` (`service_config.toml`, `file_index.bin`, `content_index\`, `service.log`).
- **Chế độ Standalone**: `%LOCALAPPDATA%\SearchFile\`.
- **Cấu hình cá nhân**: `%APPDATA%\SearchFile\config.toml`, `%LOCALAPPDATA%\SearchFile\frecency.json`, `clipboard.json`, `ui.log`.

---

## Biên dịch từ mã nguồn

Yêu cầu **Rust** (`>= 1.89`, edition `2024`).

### Cách 1: Toolchain MSVC (hoặc MinGW-w64 đầy đủ)
```powershell
cargo test
cargo build --release
```

### Cách 2: Toolchain `stable-x86_64-pc-windows-gnu` kèm `llvm-tools` (không cần cài MSVC / MinGW)
```powershell
$sys = rustc --print sysroot
$bin = "$sys\lib\rustlib\x86_64-pc-windows-gnu\bin"
$env:PATH = "$bin;$sys\bin;$env:PATH"
Copy-Item "$bin\llvm-ar.exe" "$env:TEMP\llvm-dlltool.exe" -Force
$env:RUSTFLAGS = "-C dlltool=$env:TEMP\llvm-dlltool.exe"
cargo rustc --release --bin SearchFile -- -C linker="$bin\rust-lld.exe" -C linker-flavor=ld.lld
```

File đầu ra duy nhất: `target\release\SearchFile.exe`.

---

## Giấy phép

Phát hành theo giấy phép [MIT](LICENSE).
