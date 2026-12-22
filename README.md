# Shiba

Một bot Discord đơn giản cho server của tác giả: nhạc, trò chơi và vài lệnh vui, viết bằng Rust
trên [turto](https://github.com/phoxwupsh/turto) của `phoxwupsh`. Bot thay cho [con bot Python cũ](https://github.com/minhtringuyennn/Shiba-the-house-keeper-DiscordBot), giữ nguyên
tên, lệnh và cách nói của nó.

Lệnh nhạc dùng slash command (`/play`, `/skip`), còn mấy lệnh khác thì gõ với prefix `>` (`>mock`, `>help`).
Mấy lệnh nhạc cũng vẫn chạy được với prefix.

## Thiết lập

### 1. Tạo bot

1. Vào [Discord Developer Portal](https://discord.com/developers/applications) → **New Application**.
2. Mở tab **Bot** → **Reset Token** và copy token lại.
3. Cùng tab **Bot** đó, ở phần **Privileged Gateway Intents**, bật **MESSAGE CONTENT INTENT**. Không có intent này thì
   bot không đọc được nội dung tin nhắn, nên mấy lệnh `>mock`, `>shout`, `>confession` sẽ xem mọi tin nhắn là rỗng.

### 2. Mời bot vào server

Copy link dưới đây, thay `your_application_id` bằng Application ID của bot
(Developer Portal → Applications → *bot của bạn* → General Information), rồi mở link đó trong trình duyệt:

```
https://discord.com/api/oauth2/authorize?client_id=<your_application_id>&permissions=36718592&scope=bot+applications.commands
```

Hoặc dùng Developer Portal → **OAuth2** → **URL Generator**, chọn:

**Scopes**
- `bot`
- `applications.commands`

**Bot permissions**
- Send Messages
- Embed Links
- Connect
- Speak
- Use Voice Activity
- Manage Messages, nếu muốn `>delete` xoá được nhiều tin nhắn (link ở trên chưa có quyền này)

### 3. Điền `.env`

Copy `.env.example` thành `.env` nằm cùng chỗ với file thực thi, rồi điền vào:

```
DISCORD_TOKEN=<token của bot>
PREFIX=
LOG_CHANNEL=
REDDIT_CLIENT_ID=
REDDIT_CLIENT_SECRET=
TENOR_API_KEY=
DATABASE_URL=
```

| Biến | Để làm gì | Bỏ trống thì sao |
|---|---|---|
| `DISCORD_TOKEN` | Token của bot, bắt buộc | Bot không chạy |
| `PREFIX` | Prefix cho các lệnh của Shiba, ví dụ `>mock` | Mặc định là `>` |
| `LOG_CHANNEL` | Channel id để gửi log lệnh vào | Không có log |
| `REDDIT_CLIENT_ID` | Key của app Reddit, cho `>meme` và `>mademeuwu` | Hai lệnh đó báo Reddit đang lỗi |
| `REDDIT_CLIENT_SECRET` | Key của app Reddit | Như trên |
| `TENOR_API_KEY` | Key Tenor, cho `>hasagiii` | Dùng một GIF Yasuo có sẵn |
| `DATABASE_URL` | Đường dẫn tới file SQLite của bot | Dùng `sqlite://shiba.db?mode=rwc` |

> Prefix lấy từ `PREFIX` trong `.env`; để trống hay không có biến đó thì mặc định là `>`.
> `config.toml` cũng có `[shiba] prefix`, nhưng giá trị trong `.env` là giá trị cuối cùng.
> Không bao giờ commit file `.env` đã điền — chỉ commit `.env.example`.

### 4. Điền `config.toml`

Copy [`config.example.toml`](config.example.toml) thành `config.toml` nằm cùng chỗ với bot:

```shell
cp config.example.toml config.toml
```

Mỗi mục được chú thích ngay trong file. Mục `[shiba]` là của riêng con bot này:

```toml
[shiba]
prefix = ">"                      # trùng với PREFIX, xem ở trên
#log_channel = 123456789          # id channel nhận log lệnh, bỏ trống là tắt log
purge_channels = [899925135279132683]  # mấy channel được dùng >delete
[shiba.confession_channels]
# server id = channel id nhận confession
```

Hai file tuỳ chọn khác, không cần thì bỏ:

- [`help.example.toml`](help.example.toml) → `help.toml`: mấy dòng mô tả của `/help`.
- [`templates.example.toml`](templates.example.toml) → `templates.toml`: mấy dòng tin nhắn của bot.

Không có hai file đó thì bot dùng mấy dòng tiếng Việt có sẵn trong program.

### 5. Dữ liệu lưu ở đâu

Mọi thứ bot nhớ qua một lần restart — hàng đợi, setting, danh sách ban của từng server — nằm trong một
file SQLite duy nhất, `shiba.db`, cạnh chỗ chạy bot. Không phải chạy server nào khác, một bản backup là
chỉ một bản copy của file đó.

Mặc định bot dùng `sqlite://shiba.db?mode=rwc` (tạo file nếu chưa có). Muốn để file ở chỗ khác thì đặt
`DATABASE_URL` trong `.env`, ví dụ `DATABASE_URL=sqlite://D:/shiba/shiba.db`. File `*.db` và `*.db-*` đã
có trong `.gitignore` nên không bị commit.

Lần chạy đầu tiên, nếu cạnh bot có sẵn `guilds.json` của con bot Python cũ thì bot nhập hết vào database
rồi đổi tên file đó thành `guilds.json.imported`; lần sau chỉ đọc database. Đường dẫn đó vẫn đổi được bằng
`--guilds`.

### 6. Chạy bot

Cần Rust từ bản `1.88` trở lên và CMake.

Phát trực tiếp (YouTube live, kênh radio `.m3u8` kiểu VOV) thì cần thêm `ffmpeg` nằm trong `PATH`. Mấy bài
thông thường không cần — chỉ có live mới qua `ffmpeg`. Không có `ffmpeg` thì `/play` một link live báo
`Muốn phát trực tiếp thì cần cài ffmpeg.` và bài đó không vào hàng đợi.

```shell
cargo build --release
```

Sau đó chạy `target/release/shiba` (Windows: `target\release\shiba.exe`). Chạy không có tham số gì thì dùng hết
mặc định:

```shell
./shiba
```

Xem các tham số bằng `-?` hay `--usage`:

```
Usage: shiba [OPTIONS]

Options:
  -?, --usage             show the usage
      --config <FILE>     path to config file [default: config.toml]
      --guilds <FILE>     path to a guilds data file, imported once into an empty database [default: guilds.json]
      --help <FILE>       path to help messages file [default: help.toml]
      --templates <FILE>  path to message templates file [default: templates.toml]
```

Dừng bot bằng `Ctrl` + `C` để bot kịp ghi lần cuối. Mỗi lệnh thay đổi hàng đợi hay setting đều được ghi
vào `shiba.db` ngay khi nó xảy ra, nên mất điện hay đóng cửa sổ thì chỉ mất đúng cái đang làm dở.

Muốn xem thêm thông tin để báo bug thì bật log debug bằng biến môi trường `TURTO_LOG`:

```powershell
$env:TURTO_LOG="debug"
.\shiba.exe
```

```bash
export TURTO_LOG=debug
./shiba
```

### Chạy với Docker

`Dockerfile` và `docker-compose.yml` có sẵn trong repository. Image có `ffmpeg`, nên mấy hiệu ứng
âm thanh của `/filter` chạy được.

```shell
docker build -t shiba .
docker run --env-file .env \
  -v "$(pwd)/config.toml:/app/config.toml" \
  -v "$(pwd)/data:/app/data" \
  -e DATABASE_URL="sqlite:///app/data/shiba.db?mode=rwc" \
  shiba
```

Hoặc dùng compose, vốn tự đọc `.env` và mount thư mục `./data`:

```shell
docker compose up --build
```

`DATABASE_URL` trỏ vào `shiba.db` bên trong thư mục `./data` được mount vào container, chứ không
mount riêng một file: SQLite WAL cần `-wal` và `-shm` nằm cạnh `shiba.db`, nên cả thư mục mới đủ.

## Lệnh

Gõ `/` trong Discord để xem toàn bộ slash command, hoặc `>help` để xem mấy lệnh prefix. `/help <lệnh>` mô tả chi
từng lệnh.

### Nhạc: tên lệnh mới và tên lệnh cũ

Mấy lệnh nhạc của bot cũ giờ là slash command. Prefix vẫn gọi được, alias cũng giữ nguyên.

| Bot cũ | Lệnh mới | Vẫn gõ được với prefix |
|---|---|---|
| `>play`, `>p` | `/play` | `>play`, `>p`, `>resume` |
| `>now`, `>current`, `>np`, `>playing` | `/playwhat` | `>now`, `>current`, `>np`, `>playing` |
| `>loop` | `/repeat` | `>loop`, `>repeat` |
| `>queue`, `>q` (xem hàng đợi) | `/playlist` | `>queue`, `>q`, `>playlist` |
| `>join`, `>summon` | `/join` | `>join`, `>summon` |
| `>leave`, `>disconnect` | `/leave` | `>leave`, `>disconnect` |
| `>skip`, `>s` | `/skip` | `>skip`, `>s` |
| `>pause`, `>stop`, `>shuffle`, `>remove`, `>volume`, `>resume` | `/pause`, `/stop`, `/shuffle`, `/remove`, `/volume`, `/play` | như vậy, không có alias cũ |

Vài chỗ tên đổi nghĩa, để ý một chút:

- `>queue` của bot cũ là *xem* hàng đợi, nên nó giờ là `/playlist`. Muốn **thêm** bài vào cuối hàng đợi thì dùng
  `/queue`.
- `/play <tên bài>` là một tên bài, không phải link: Shiba tự tìm tên đó. Đang có bài phát thì bài mới được xếp
  vào cuối hàng đợi, khác bot cũ là cắt ngang bài đang nghe.
- `/skip` cần vote: người gọi bài thì skip được ngay, người khác thì phải đủ số người nghe trong voice channel,
  nhiều nhất 3 phiếu.
- `/insert` và `/queue` cũng nhận cả link lẫn tên bài hát, Shiba tự tìm tên đó.

### Lệnh nhạc của riêng bot này

Mấy lệnh này chỉ có ở bot mới. Mọi lệnh nhạc vẫn gõ được với prefix `>`, nên cột **Alias** là những tên ngắn để
gõ như vậy (ví dụ `>fw`, `>undo`).

| Lệnh | Alias | Để làm gì |
|---|---|---|
| `/insert <bài>` | | Thêm bài vào **đầu** hàng đợi |
| `/queue <bài>` | | Thêm bài vào cuối hàng đợi |
| `/seek <giây>` | | Tua tới một thời điểm trong bài đang phát |
| `/clear` | | Xoá sạch hàng đợi |
| `/autoleave` | `247` | `/autoleave off` (`>247`) thì ở lại phát 24/7, không tự rời khi hàng đợi hết |
| `/ban`, `/unban`, `/about`, `/help` | | Ban, bỏ ban, thông tin bot và cách dùng từng lệnh |
| `/back` | | Phát lại bài đã phát ngay trước bài này |
| `/history [trang]` | | Xem mấy bài server đã phát trong lần này, bài vừa phát nằm ở đầu |
| `/nextup` | `next` | Xem bài sẽ được phát sau bài này |
| `/skipto <vị trí>` | | Phát bài ở vị trí đó, bỏ mấy bài trước nó, đi qua vote skip như `/skip` |
| `/move <từ> <đến>` | | Chuyển bài trong hàng đợi sang vị trí khác |
| `/swap <a> <b>` | | Đổi chỗ hai bài trong hàng đợi |
| `/reverse` | | Đảo ngược thứ tự hàng đợi, bài đang phát thì giữ nguyên |
| `/replay` | | Nghe lại bài đang phát từ đầu |
| `/grab` | | Gửi tên và link bài đang phát vào tin nhắn riêng của bạn |
| `/forward [giây]` | `fw` | Tua tới trước trong bài đang phát, mặc định 10 giây |
| `/backward [giây]` | `bw` | Tua ngược lại trong bài đang phát, mặc định 10 giây |
| `/removelast` | `undo` | Xoá bài cuối cùng trong hàng đợi |
| `/removedupes` | `rmdupes` | Xoá mấy bài có cùng một link, giữ lại bài đầu tiên |
| `/removeuser @người` | `rmuser` | Xoá hết bài một người đã kêu |
| `/removeabsent` | `rmabsent` | Xoá bài của mấy người không còn ở voice channel |
| `/autoplay [on|off]` | | Hàng đợi hết thì phát tiếp từ bản mix YouTube của bài vừa nghe; không nhập gì thì đổi trạng thái hiện tại |
| `/lyrics [tên bài]` | | Lời bài đang phát, hoặc của một bài bạn nêu tên |
| `/collection save\|load\|list\|show\|add\|delete\|rename` | `pl` | Playlist riêng của bạn: lưu bài đang phát và hàng đợi, nạp lại sau (`load <tên> [@chủ]` nạp được của người khác) |
| `/search <tên> [playlist]` | | Tìm 5 kết quả rồi bấm số để xếp kết quả đó vào hàng đợi; chữ `playlist` cuối cùng thì tìm playlist |
| `/radio <tên đài>` | | Tìm đài trực tiếp theo tên trên radio-browser rồi bấm số để chọn (`>radio vov`), mỗi trang 5 đài, bấm ◀ ▶ để xem thêm; chọn đài là chuyển sang nghe ngay, hàng đợi giữ nguyên; chỉ có một đài khớp thì phát luôn; không nhập tên thì liệt kê các đài gợi ý theo thể loại; cần `ffmpeg` như mọi nguồn phát trực tiếp |
| `/profile [@người]` | `me` | Mấy bài một người đã kêu, thời gian nghe được, top 5 bài và điểm đoán bài của họ |
| `/topsongs [week\|month\|all]` | `top` | Mấy bài server nghe nhiều nhất, trong tuần (7 ngày), tháng (30 ngày) hay tất cả |
| `/leaderboard` | `lb` | Bảng 10 người có điểm đoán bài cao nhất của server |

Mỗi bài bắt đầu phát là một lần nghe, được ghi lại trong `shiba.db` (bảng `plays`) để mấy lệnh trên đếm được; clip của game đoán bài thì không, vì không ai nghe nó.

Đoán bài hát thì có mấy cách gọi; các tên trong cột **Alias** là lệnh prefix, vì game này vốn của bot Python cũ:

| Lệnh | Alias | Để làm gì |
|---|---|---|
| `/guess start [số lượt] [playlist|thể loại|chữ]` | `>guess`, `>gts` | Bắt đầu một game, mặc định 10 lượt, số lượt từ 1 tới 30 |
| `/guess stop` | `>guess stop`, `>stopguess` | Kết thúc game và công bố điểm |
| `/guess genre add <tên> <link|chữ>` | | Lưu một thể loại cho server (cần admin) |
| `/guess genre remove <tên>` | | Xoá một thể loại của server (cần admin) |
| `/guess genre list` | | Xem mấy thể loại của server |
| `/gskip` | | Vote kết thúc lượt đang đoán, cần một nửa số người đang chơi |

`/help <tên lệnh>` chọn tên lệnh bằng autocomplete, nên lệnh nào cũng tra được.

### Mấy lệnh khác (prefix `>`)

| Lệnh | Alias | Để làm gì |
|---|---|---|
| `>help` | | Xem danh sách lệnh của Shiba |
| `>mock` | | `Câữ CHữ KHIÊu khícH` nội dung |
| `>shout` | | Hét lên, thêm `!!!!!` |
| `>uwuwu` | `uwu`, `UwU`, `owo`, `OwO` | `owo what is this` |
| `>etou` | | Đảo lại nội dung |
| `>penis` | | `How long is yours?` |
| `>simprate` | | `Bạn yêu người yêu bạn thế nào` |
| `>at` | `nhagiatran`, `nvat` | Đệ nhất giả trân, tiên tri zũ chụ |
| `>shiba` | | Ảnh Shiba |
| `>corgi` | | Ảnh corgi |
| `>gud` | `gudbot`, `gudboy` | Chúc ngủ ngon |
| `>hasagiii` | `hasagi`, `yasou` | Ảnh Yasuo |
| `>finee` | `fine`, `imfine` | Ảnh mừng cho ai vừa vui |
| `>tyat` | `thankyou`, `thankyouAT` | Cảm ơn ai đó |
| `>trongtruonghop` | `tth`, `ca` | Trong trường hợp… |
| `>dungbuon` | `buon`, `bun` | Đừng buồn |
| `>thuoc` | `thuocanthan`, `anthan` | Ảnh thuốc an thần |
| `>pong` | `ponk`, `bonk` | Ảnh bonk |
| `>luvu` | `luv`, `sendluv` | Ảnh tặng nhau |
| `>hugmeuwu` | `hug`, `sendhug` | Ảnh ôm |
| `>kkk` | | Ảnh cười |
| `>roll` | | Random người trong voice channel, mặc định 5 giây, tối đa 90 giây |
| `>rollroom` | | Như `>roll` nhưng không random chính người gọi |
| `>listroom` | | Xem ai đang ở trong channel |
| `>choose` | | `>choose a, b, c` → chọn ngẫu nhiên một cái |
| `>remainTurn` | | Số lượt chơi còn lại, từ 1 tới 20 |
| `>meme` | | Meme ngẫu nhiên từ Reddit |
| `>mademeuwu` | | Ảnh dễ thương ngẫu nhiên từ Reddit |
| `>createvote` | | Gắn emoji reaction lên tin nhắn gần nhất |
| `>remove_msg` | `rmmsg`, `delete` | Xoá tin nhắn, mặc định 5 tin nhắn, nhiều nhất 100 |
| `>confession` | `cfs` | Gửi confession ẩn danh, chỉ dùng được trong DM |

## Tác giả

Bot: Bạch Ngọc Minh Tâm và Nguyễn Minh Trí (con bot Python cũ).
Phần nhạc và khung bot: [turto](https://github.com/phoxwupsh/turto) của `phoxwupsh`, giấy phép [MIT](LICENSE).