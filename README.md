# iPadOS Hub Pro (iPad mini 1 / iOS 9.3.5)

Server điều khiển YouTube (H.264/HLS), Đọc báo (Reader 60fps), và Trình duyệt Chrome từ xa cho iPad mini 1 (A1432).

## 1. Deploy Cloud 1-Click lên Render (miễn phí)

Nhấn vào liên kết sau để triển khai trực tiếp từ GitHub lên Render bằng `render.yaml` + `Dockerfile`:

- **Deploy 1-Click**: `https://render.com/deploy?repo=https://github.com/hoangtainguyen101/ipad-hub`
- **Mã PIN mặc định**: `1432` (cấu hình qua biến môi trường `HUB_PIN`).
- **Tùy chọn YouTube Cookies**: nếu YouTube chặn IP máy chủ cloud, thêm Environment Variable `YT_COOKIES_B64` (nội dung file `cookies.txt` mã hóa Base64) trên Render Dashboard.

## 2. Chạy Local trên Windows

Chạy file biên dịch sẵn:

```powershell
.\target\release\ipad-hub.exe
```

Hoặc tùy chỉnh cổng / mã PIN qua biến môi trường (`PORT` mặc định `8080`, `HUB_PIN` để bật khóa PIN):

```powershell
$env:PORT = "8080"
$env:HUB_PIN = "1432"
.\target\release\ipad-hub.exe
```

Khi khởi động, server sẽ in ra địa chỉ LAN (ví dụ `http://192.168.1.x:8080`). Nhấn `Ctrl+C` để tắt sạch server cùng các tiến trình con (`ffmpeg.exe` / `chrome.exe`).

Nếu Safari trên iPad không truy cập được qua Wi-Fi, mở cổng 8080 trong Windows Firewall (PowerShell Administrator) và kiểm tra mạng Wi-Fi đang ở chế độ **Private**:

```powershell
New-NetFirewallRule -DisplayName "iPadOS Hub 8080" -Direction Inbound -LocalPort 8080 -Protocol TCP -Action Allow
```

## 3. Mở trên iPad mini 1 & thêm ra Màn hình chính

1. Mở **Safari** trên iPad, truy cập URL Render sau khi deploy (hoặc địa chỉ LAN khi chạy local), nhập PIN `1432` nếu được yêu cầu.
2. Nhấn **Chia sẻ (Share)** -> **Thêm vào Màn hình chính (Add to Home Screen)** -> **Thêm (Add)**.
3. Chạm biểu tượng **iPadOS Hub Pro** ngoài màn hình chính để dùng toàn màn hình như ứng dụng iPadOS.
