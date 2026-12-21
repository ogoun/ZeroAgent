# Проверка ZeroAgent на Linux с хоста Windows

Для обычной Linux-машины достаточно `cargo test --locked -p za-store -p za-agent -p zero-agent -p zero-agent-relay`. Описанный здесь вариант полезен на Windows без дистрибутива WSL. Он запускает девять выбранных программ для Linux в изолированной виртуальной машине. Журнал и рабочие каталоги хранятся в оперативной памяти гостя. После выключения машины они исчезают.

## Сборка

В корне репозитория откройте отдельное окно PowerShell. Нужны rustc из тулчейна проекта с целью `x86_64-unknown-linux-musl`, Python 3.12 и Zig 0.15.2. Укажите полный путь к своему Zig. Для отдельной копии достаточно установить колесо `ziglang==0.15.2` в виртуальное окружение под `target`. Все команды ниже используют один и тот же каталог сборки. Его написание важно, поскольку Cargo записывает пути в тестовые программы.

```powershell
$z = Join-Path $PWD 'target/linux-check-guest'
New-Item -ItemType Directory -Force -Path "$z/tmp" | Out-Null
$env:TEMP = "$z/tmp"
$env:TMP = $env:TEMP
$env:CARGO_TARGET_DIR = [IO.Path]::GetFullPath("$z/cargo")
$env:CARGO_INCREMENTAL = "0"
$env:CARGO_PROFILE_DEV_DEBUG = "0"
$env:CARGO_PROFILE_TEST_DEBUG = "0"
$env:ZA_ZIG = (Get-Command zig.exe).Source
$env:ZIG_GLOBAL_CACHE_DIR = "$z/zigcache"
$env:ZIG_LOCAL_CACHE_DIR = "$z/ziglocal"
$env:CC_x86_64_unknown_linux_musl = "$z/zigcc.exe"
$env:AR_x86_64_unknown_linux_musl = "$z/zigar.exe"
$env:CFLAGS_x86_64_unknown_linux_musl = "-fno-sanitize=undefined"
$env:CARGO_TARGET_X86_64_UNKNOWN_LINUX_MUSL_LINKER = "$(rustc --print sysroot)/lib/rustlib/x86_64-pc-windows-msvc/bin/rust-lld.exe"
rustc --edition 2024 scripts/zigcc.rs -o "$z/zigcc.exe"
Copy-Item -LiteralPath "$z/zigcc.exe" -Destination "$z/zigar.exe"
$target = "x86_64-unknown-linux-musl"
cargo build --target $target --locked -p zero-agent --bin bfg
cargo test --no-run --target $target --locked -p za-store -p za-agent -p zero-agent -p zero-agent-relay
```

[Обёртка](../scripts/zigcc.rs) переводит название цели для Zig. В этой диагностической сборке C-библиотеки собираются без UBSan, поскольку финальную линковку выполняет rust-lld. Санитайзеры потребуют отдельной конфигурации.

## Запуск

Подготовьте [QEMU для Windows](https://qemu.weilnetz.de/w64/) и [Alpine virt x86_64](https://dl-cdn.alpinelinux.org/alpine/v3.22/releases/x86_64/). Сверьте SHA-512 установщика QEMU и SHA-256 ISO с файлами контрольных сумм на сайтах поставщиков. Для воспроизведения [измерения](research/2026-12-19-linux-guest.json) использованы qemu-w64-setup-20261218.exe и alpine-virt-3.22.8-x86_64.iso. Пример с 7-Zip и bsdtar извлекает только нужные файлы в каталог проверки. Заранее положите оба архива в `$z`.

```powershell
$seven = (Get-Command 7z.exe).Source
& $seven x "$z/qemu-w64-setup-20261218.exe" "-o$z/qemu" 'qemu-system-x86_64.exe' '*.dll' 'share/*.bin' 'share/*.rom'
& $seven x "$z/alpine-virt-3.22.8-x86_64.iso" "-o$z/alpine" 'boot/vmlinuz-virt' 'boot/initramfs-virt'
& $seven x "$z/alpine/boot/initramfs-virt" "-o$z/alpine"
bsdtar -xf "$z/alpine/initramfs-virt~" -C "$z/alpine" bin/busybox lib/ld-musl-x86_64.so.1
python -B -X utf8 scripts/linux_guest.py --qemu "$z/qemu/qemu-system-x86_64.exe" --alpine "$z/alpine" --target-dir "$env:CARGO_TARGET_DIR"
```

[Сценарий](../scripts/linux_guest.py) собирает initramfs с исполняемыми файлами и эталонными данными репозитория. Сетевой адаптер, общие каталоги и диски хоста отсутствуют. Для теста relay доступен loopback внутри гостя. Имя из `CARGO_BIN_EXE_bfg` содержит обратные косые черты Windows. В госте по этому пути стоит `exec /bin/bfg "$@"`, чтобы интерфейс видел обычное имя приложения.

Успех требует строки `GUEST_EXIT 0` и результата каждой программы. Для короткого повтора можно указать `--suites crash r0_acceptance trace`. При нескольких сборках одной программы в каталоге сценарий откажется выбирать файл наугад. Укажите точное имя из вывода `cargo test --no-run`, например `--suites journal --binary journal-f1d2eaada350a5e8`. Для каждой неоднозначной программы нужен отдельный `--binary`. Время под эмуляцией нельзя использовать для оценки задержек на физическом оборудовании. Проверка охватывает остановку процесса, без эмуляции потери питания диска.

## Восстановление Оператора

Для проверки потери подтверждения при доставке отчёта запустите отдельную программу в том же окружении.

```powershell
cargo test --target $target --locked -p zero-agent --test operator_guest --no-run
python -B -X utf8 scripts/linux_guest.py --qemu "$z/qemu/qemu-system-x86_64.exe" --alpine "$z/alpine" --target-dir "$env:CARGO_TARGET_DIR" --suites operator_guest
```

Контроллер принимает отчёт о слушающих TCP-портах и закрывает соединение до отправки подтверждения. Следующий процесс узла доставляет сохранённый результат. Тест сверяет всю историю, проверяет отказ при отсутствии разрешения и отзыв привязки. Для Windows выполните `cargo test --locked -p zero-agent --test operator_guest` без указания цели.

## Обрыв ответа через relay

Для отдельного теста с TLS соберите также сам relay. Программа `relay_control` запускает два дочерних процесса, создаёт временный сертификат и использует имитацию Vault. Учётные данные пользователя не требуются.

```powershell
cargo build --target $target --locked -p zero-agent-relay
python -B -X utf8 scripts/linux_guest.py --qemu "$z/qemu/qemu-system-x86_64.exe" --alpine "$z/alpine" --target-dir "$env:CARGO_TARGET_DIR" --suites relay_control
```

При нативном запуске укажите абсолютный путь к локальному исполняемому файлу relay в `BFG_TEST_RELAY` и выполните `cargo test --locked -p zero-agent --test relay_control -- --ignored`.
