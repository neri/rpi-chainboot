# rpi-chainboot 設計書

Raspberry Pi ベアメタル開発用 シリアル・ブートローダー

- 版: 0.2
- 日付: 2026-09-20
- 状態: §12 の決定事項はすべて推奨案で確定し、実装済み。QEMU (raspi3b) で以下を検証済み:
  自己再配置 / EL3→EL2 ドロップ / progB による転送・CRC照合・起動 /
  **lrzsz `sb` (= minicom) からの転送・起動** / ホストによる起動拒否と待機状態への復帰 / 再転送

---

## 1. 目的と背景

Raspberry Pi でベアメタル開発をする際、ビルドのたびに SD カードを抜き差しするのが非効率。
UART 経由で `kernel8.img` をデバイスに転送し、そのまま実行することで
「ビルド → 数秒で実機実行」のループを実現する。

SD カードには progA (本ローダー) を一度だけ書き込み、以後は電源リセットのみで運用する。

## 2. 成果物

| 名前 | 通称 | 役割 | 言語 / ターゲット |
|---|---|---|---|
| progA | `chainboot` | デバイス側ブートローダー (SD に置く `kernel8.img`) | Rust / `aarch64-unknown-none` |
| progB | `chainboot-send` | ホスト側 転送プログラム兼シリアルモニタ | Rust / ホストネイティブ |
| progC | `hello` | 受信テスト用カーネル | Rust / `aarch64-unknown-none` |

---

## 3. 質問への回答 (1) — zmodem 等を採用すれば progB は不要か？

### 結論

**「汎用モニタだけで運用できる」状態は達成すべきであり、達成可能。ただし採用すべきは ZMODEM ではなく YMODEM-1K。そして progB 自体は「不要になる」のではなく「必須ではなくなる」形にするのが最適。**

### 3.1 汎用モニタ代用の可否

可能。Linux/macOS の `minicom` は `lrzsz` パッケージの `sx`/`sb`/`sz`
(XMODEM/YMODEM/ZMODEM) を外部プログラムとして呼び出してファイル送信する。
`minicom` の `Ctrl-A S` → プロトコル選択 → ファイル選択、で転送でき、
転送後はそのままターミナルに戻るため、
「progB はそのままシリアルモニターになれば理想」という要件は minicom がそのまま満たす。

同様に使えるもの: `picocom --send-cmd "sb -vv"`, `tio`, `TeraTerm` (Windows, YMODEM/XMODEM/ZMODEM 内蔵)。
`screen` は単体ではファイル送信不可。

したがって **progA が lrzsz 互換の受信側を実装していれば、progB が無くても運用できる**。

### 3.2 なぜ ZMODEM ではなく YMODEM-1K か

| 観点 | XMODEM-1K | **YMODEM-1K (推奨)** | ZMODEM |
|---|---|---|---|
| 受信側実装量 (no_std, 自前) | 約 200 行 | **約 250 行** | 約 1000〜1500 行 |
| ファイルサイズが事前に分かる | ✗ (パディングで不明) | **✓ (block0 に size)** | ✓ |
| ファイル名が分かる | ✗ | **✓** | ✓ |
| 誤り検出 | CRC16/block | **CRC16/block** | CRC16 or CRC32/subpacket |
| 完了の相互確認 | EOT/ACK | **EOT/ACK + 終端 block0/ACK** | ZFIN/ZFIN |
| 転送方式 | ロックステップ (1 block ごと ACK) | **ロックステップ** | ストリーミング (窓なし連続送出) |
| フロー制御なしでの安全性 | **高** | **高** | 低 (受信が詰まると取りこぼす) |
| 外部 crate 依存 | 不要 | **不要** | 実質必要 |
| 115200bps での実効速度差 | ほぼ同じ | **ほぼ同じ** | ほぼ同じ |

補足:

- **速度差はほとんど無い。** 115200 8N1 の上限は 11.52 KB/s。
  YMODEM-1K は 1029 バイト送って ACK 1 バイトを待つだけなので、
  1 ブロック 88.9ms に対し往復待ちは 1〜2ms 程度、オーバーヘッドは 2% 未満。
  ZMODEM のストリーミングが効くのは遅延の大きい回線 (モデム/TCP 経由) の場合で、
  30cm の USB-TTL ケーブルでは利点にならない。
- **ZMODEM はフロー制御なしの高速化と相性が悪い。**
  将来 921600bps に上げる場合 (§8.5)、ZMODEM は送信側が止まらないため
  受信側の FIFO オーバーランのリスクがある。YMODEM はブロック単位で必ず止まるので安全。
- **ブートローダーは自分で全部読めるべき。** progA はデバッグ手段が UART しかない最下層のコード。
  1000 行超の ZMODEM ステートマシン (ZDLE エスケープ、hex/binary ヘッダ、サブパケット、
  リカバリ) をブラックボックスとして抱えるのは、得られる利点に見合わない。
- **ZMODEM を使うなら** `zmodem2` crate (v0.7.2, 2026-08-05, MIT/Apache-2.0) が
  `no_std` かつ heapless で、I/O を呼び出し側が所有する `poll()` → `Action` 型の
  ステートマシン API を提供しており、技術的には progA に組み込める。
  ただし依存 (`bitflags`, `hex`, `thiserror`) が増える。
  → **v1 では採用しない。将来 `--features zmodem` で追加可能な構造にはしておく (§8.5)。**

### 3.3 ハンドシェイク要件との整合

要件「progA と progB は最初に簡単なハンドシェイクをしてお互いの存在を確認してから送信すること」は、
YMODEM の標準シーケンスがそのまま満たす。

- progA → progB: `'C'` (0x43) を 3 秒周期で送出 = **「私は生きていて受信待ちだ」の表明**
- progB → progA: block0 (ファイル名 + サイズ) = **「送信側が存在し、これから何を送るか」の表明**
- progA は block0 を受けた時点で相手の存在を確認し、サイズ上限チェックを行ってから ACK を返す

さらに progA は待機中に人間/progB の両方が読める banner 行を出すため (§6.2)、
minicom 利用時は目視でハンドシェイク成立を確認できる。

### 3.4 完了確認要件との整合

要件「少なくとも最後に正常に転送完了したことをお互い確認できること」も標準シーケンスで満たす。

1. 最終データブロックに対する ACK → 送信側が全データ受領を知る
2. `EOT` → `NAK` → `EOT` → `ACK` → 双方がデータ終端を合意
3. progA が `'C'` → progB が終端 block0 (空ファイル名) → progA が `ACK` → バッチ終了合意

加えて独自の上乗せ確認を行う (§7.4):

4. progA が受信イメージ全体の CRC32 と実サイズを人間可読行で出力
5. progA は 500ms だけ `'A'` (abort) を待ち、来なければジャンプ
   - progB は自分で計算した CRC32 と突き合わせ、不一致なら `'A'` を送ってジャンプを中止させる
   - minicom 利用時は何も送られないので自動的にジャンプする (= 汎用モニタ互換)

### 3.5 それでも progB を作る理由

progB は「無いと動かない部品」ではなく「1 コマンドで回すための部品」と位置づける。

- `make run` 一発で 転送 → モニタ まで到達できる (minicom は対話操作が 5 手必要)
- banner 行のパースによる自動リトライ、電源投入待ち (`--wait`)
- 転送後の CRC32 自動照合 (§3.4-5)
- DTR/RTS によるハードウェアリセット (将来, §8.5)
- 外部依存なしの単一バイナリ (lrzsz 不要, Windows でも動く)

**この構成の利点は、progB に不具合があっても minicom にフォールバックできること。**
プロトコルを lrzsz 互換に固定することで、progB は「性能や信頼性の要」ではなく
「利便性のレイヤ」に降格し、プロジェクト全体のリスクが下がる。

---

## 4. 全体構成

```
   ホスト (Linux/macOS/Windows)                    Raspberry Pi 3/4
  ┌────────────────────────────┐                 ┌───────────────────────────┐
  │ progB  chainboot-send      │                 │ SD: bootcode/start.elf    │
  │  ├ YMODEM-1K sender        │   USB-TTL       │     config.txt            │
  │  ├ banner parser           │  GPIO14/15      │     kernel8.img = progA   │
  │  └ terminal (raw tty)      │◄──115200 8N1───►│                           │
  │                            │   (フロー制御なし) │ progA  chainboot          │
  │ または minicom + lrzsz      │                 │  ├ 自己再配置 → 0x02000000 │
  └────────────────────────────┘                 │  ├ YMODEM-1K receiver     │
                                                 │  └ jump → 0x00080000      │
                                                 │        = progC / 任意kernel│
                                                 └───────────────────────────┘
```

---

## 5. 対象ハードウェアと前提

### 5.1 対応機種

| 機種 | SoC | ペリフェラルベース | v1 対応 |
|---|---|---|---|
| RPi 3B / 3B+ / 3A+ | BCM2837 | `0x3F00_0000` | **対応** |
| RPi Zero 2 W | BCM2710A1 | `0x3F00_0000` | 対応 (3 と同一扱い) |
| RPi 2 v1.2 | BCM2837 | `0x3F00_0000` | 対応 (同上、未検証) |
| RPi 4B / 400 / CM4 | BCM2711 | `0xFE00_0000` | **対応** |
| RPi 5 / CM5 | BCM2712 | RP1 経由で全く別 | **対象外** (§8.5) |
| RPi 1 / Zero / Zero W | BCM2835 | — | 対象外 (armv6, 32bit) |
| M5Stack CardputerZero (CM0) | RP3A0 (BCM2837) | `0x3F00_0000` | 対応 (Grove 端子の UART、§5.5) |

機種判定は **MIDR_EL1 の実装番号を第一手段**とする (DTB 非依存で QEMU でも動くため)。

| MIDR part | コア | 判定 |
|---|---|---|
| `0xD03` | Cortex-A53 | `0x3F00_0000` |
| `0xD08` | Cortex-A72 | `0xFE00_0000` |
| `0xD0B` | Cortex-A76 | BCM2712 → 非対応としてエラー表示 |

DTB が渡されている場合は `/compatible` (`brcm,bcm2837` / `brcm,bcm2711`) で
クロスチェックし、矛盾があれば DTB を優先してその旨を表示する。

### 5.2 UART

- PL011 (UART0) を GPIO14 (TXD) / GPIO15 (RXD) に ALT0 で割り当てる
- **RPi3/4 ともに既定では PL011 が Bluetooth に接続されている**ため、
  `config.txt` に `dtoverlay=disable-bt` (BT を殺して PL011 を GPIO へ) が必要
  - `dtoverlay=miniuart-bt` でも PL011 は GPIO に出るが、BT が mini UART を使うため
    `core_freq` 固定が必要になる。**`disable-bt` を推奨**
- GPIO プルアップ/ダウンの解除手順が RPi3 と RPi4 で異なる点に注意
  - BCM2837: `GPPUD` (+0x94) / `GPPUDCLK0` (+0x98) の 2 段シーケンス
  - BCM2711: `GPIO_PUP_PDN_CNTRL_REG0` (+0xE4) に直接書き込み
- 実際には firmware (`enable_uart=1`) が既に設定済みだが、progA は自前で再初期化する

### 5.3 SD カードに必要なもの

```
/boot/
  bootcode.bin     (RPi3 のみ。RPi4 は EEPROM 起動なので不要)
  start.elf, fixup.dat        (RPi3)
  start4.elf, fixup4.dat      (RPi4)
  bcm2710-rpi-3-b.dtb 等      (DTB。無くても progA は動くが推奨)
  config.txt
  kernel8.img      ← progA
```

`config.txt`:

```ini
arm_64bit=1            # 古い firmware 向け。kernel8.img 名なら通常不要だが明示
enable_uart=1
dtoverlay=disable-bt
# uart_2ndstage=1      # firmware 側のブートログも見たい場合
# device_tree_address=0x03000000   # DTB 配置を固定したい場合 (§6.4)
```

### 5.4 ホスト側

- USB-TTL シリアル変換 (CP2102 / FT232 / CH340 等)、3.3V
- 結線: GND-GND, Pi TXD(pin8/GPIO14) → ホスト RXD, ホスト TXD → Pi RXD(pin10/GPIO15)
- **フロー制御なし (RTS/CTS なし、XON/XOFF なし)**。
  XON/XOFF はバイナリ転送を破壊するため、minicom 側でも必ず無効にすること

### 5.5 M5Stack CardputerZero

CM0 を載せた M5Stack のキャリアボード。SoC は Zero 2 W と同じだが、
**GPIO14/15 はそのままでは外に出ていない**。Grove 端子への経路は次のとおり (回路図 V0.6.1)。

```
GPIO14/15 ─ U34 FSW7227 (アナログスイッチ) ─ Grove 黄/白
              SEL = GPIO4 (LOW: UART / HIGH: I2C1)。基板上は 100k プルダウンのみ
              /EN = Grove 5V が出ている時だけ有効 (Q10 経由)
Grove 5V    ← M5IOE1 (I2C1 の 0x4F にある I/O エキスパンダ MCU) の IO4。電源投入時は OFF
```

EXT 端子 (2.54-14P) 側はさらにレベル変換 (AW39112) を通り、その電源は M5IOE1 の IO13 (EXT 5V) で入る。
progA は Grove 側だけを有効にする。

`config.txt` では対応できない (`gpio=` は SoC の GPIO しか扱えず、M5IOE1 は I2C の先にある) ため、
progA は PL011 を初期化して TX をアイドル状態にしてから、最初のバナーを出す前に `cardputer::init` で次を行う。

1. メールボックス (property チャネル, `GET_BOARD_REVISION`) で新形式リビジョンの type が
   `0x1b` (CM0) か確認する。**違えば GPIO・I2C に一切触れずに戻る** (通常の Pi では何も起きない)
2. GPIO2/3 を ALT0 にして BSC1 で 0x4F の REV (0x02) を読む。最初はレジスタ番号を書いて STOP してから読み、`0x5A` を確認できなければ repeated START でも試す。
   以降は識別に成功した方式を使う。どちらでも確認できなければ GPIO2/3 の機能を元に戻して終了
3. GPIO4 を出力 LOW にする (SoC 既定のプルアップが 100k プルダウンに勝って I2C 側が選ばれるのを防ぐ)
4. READY (0xB0) に 1 を書き、IO4 の出力値を High にして出力に切り替える。GPIO_I_L で IO4 の High を確認できなければ GPIO_DRV_L の bit3 をクリアしてプッシュプルに設定し、端子のレベルを再確認する。各レジスタの他のビットは保持する
5. Grove 5V の安定を 10ms 待ってからバナーを出す

banner の直後に、CM0 の場合だけ次のどちらかの行が出る。

```
chainboot: cardputerzero grove=uart grove5v=on
chainboot: board=cm0 cardputerzero=no
```

受信カーネルには GPIO2/3 = ALT0、GPIO4 = 出力 LOW、Grove 5V = ON の状態で渡る。

---

## 6. progA 設計

### 6.1 メモリマップ

firmware は `kernel8.img` を `0x0008_0000` にロードして実行する。
受信するカーネルも通常 `0x0008_0000` で動くことを期待するため、**progA は自分をどかす**。

```
  0x0000_0000 ┌──────────────────────────────┐
              │ firmware / spin-table 予約    │  ← 絶対に触らない
              │ (secondary core の 0xd8..0xff)│
  0x0000_1000 ├──────────────────────────────┤
              │ (未使用)                      │
  0x0008_0000 ├──────────────────────────────┤ ← DST: 受信イメージを直接ここへ書く
              │ 受信カーネル (最大 31MiB)      │    起動後はここへ br
              │                              │
  0x0200_0000 ├──────────────────────────────┤ ← progA 自己再配置先 (32MiB)
              │ progA .text/.rodata/.bss      │    実測 8.6KiB + stack 64KiB
              │ progA stack (64KiB)           │    → __stack_top = 0x020121b0
  0x0210_0000 ├──────────────────────────────┤ ← link.ld の ASSERT で衝突を検出
              │ DTB コピー (最大 1MiB)         │    受信カーネルに x0 で渡す
  0x0220_0000 └──────────────────────────────┘
```

設計上の要点:

- **受信バッファ = 最終配置先 (`0x0008_0000`)。中間バッファへ受けてから再配置、はしない。**
  - メモリ消費が半分になり、コピー処理も不要
  - **「受信対象は自己再配置できる PIE」という制約が不要になり、任意の `kernel8.img` を受け付けられる**
  - 転送失敗時は `0x80000` にゴミが残るが、ジャンプしないので無害。再転送で上書きされる
- progA の配置先 32MiB は、512MB モデル (Zero 2 W) でも安全、かつ
  GPU 予約領域 (メモリ上端) にも当たらない
- スタックは `.bss` の直後に 64KiB。リンカスクリプトの `ASSERT` で
  「イメージ + スタックが DTB 領域を侵食しないこと」を**リンク時に**検査する
- 例外ベクタは v1 では設置しない (§6.6)

### 6.2 起動シーケンス

```
firmware
  └─ 0x80000 に progA をロード、core0 のみ EL2 で実行開始、x0 = DTB addr
       │
  [_start] (.text.boot, 完全に位置独立: adr/adrp のみ使用)
       ├─ core id != 0 なら wfe ループ (念のため)
       ├─ x0 (DTB) を x19 に退避
       ├─ __chainboot_start..__chainboot_end を 0x02000000 へコピー
       ├─ dsb sy; ic iallu; isb
       └─ br  <0x02000000 側の rust_entry の絶対アドレス>
       │
  [rust_entry] (再配置後、リンク時アドレスが有効)
       ├─ .bss ゼロクリア
       ├─ SP = __stack_top
       ├─ CurrentEL 確認 (EL3 なら EL2 へ drop、§6.5)
       ├─ MIDR_EL1 で機種判定 → ペリフェラルベース決定
       ├─ UART0 (PL011) 初期化 115200 8N1 FIFO有効
       ├─ DTB を 0x02100000 へコピー (fdt ヘッダの totalsize 分, 妥当性検証)
       ├─ banner 出力
       └─ receive_loop()
       │
  [receive_loop]
       ├─ 'C' を 3 秒周期で送出しつつ block0 を待つ (無限)
       ├─ YMODEM-1K 受信 → 0x80000 に直接書き込み
       ├─ 完了 → size / crc32 を出力
       ├─ 500ms だけ 'A' (abort) を待つ → 来たら receive_loop の先頭へ戻る
       └─ boot()
       │
  [boot]
       ├─ UART TX FIFO の排出完了を待つ
       ├─ 割り込みマスク (msr daifset, #0xf)
       ├─ dsb sy; ic iallu; dsb sy; isb  (キャッシュ整合)
       ├─ x0 = DTB コピーのアドレス, x1 = x2 = x3 = 0
       └─ br 0x0008_0000
```

### 6.3 起動対象へのレジスタ規約 (ブート ABI)

Linux arm64 boot protocol のサブセットに準拠し、firmware が直接カーネルを起動した場合と
可能な限り同じ状態で渡す。

| 項目 | 値 |
|---|---|
| PC | `0x0008_0000` |
| x0 | DTB (progA がコピーしたもの) のアドレス。DTB が無い場合は 0 |
| x1, x2, x3 | 0 |
| 例外レベル | EL2 (EL3 で起動した場合は EL2 へ落としてから渡す) |
| MMU | 無効 |
| D-cache | 無効 |
| I-cache | 任意 (無効化はせず、`ic iallu` のみ実施) |
| DAIF | 全マスク |
| SP | 不定 (受信側カーネルが自分で設定する前提) |
| 他コア | firmware が置いたスピンテーブルのまま、progA は一切触らない |

### 6.4 DTB の取り扱い

firmware は DTB を低位アドレスに置くことがあり、その位置は firmware バージョンや
`device_tree_address` の設定に依存する。**受信イメージを `0x80000` に直接書くと
DTB を踏み潰す可能性がある**ため、progA は起動直後に DTB を自分の管理領域へ退避する。

1. x0 が 0 でなく、8 バイト境界で、先頭が magic `0xd00dfeed` (BE) なら DTB とみなす
2. ヘッダの `totalsize` を読み、1MiB 以下であることを確認
3. `0x0210_0000` へコピーし、以後そのアドレスを受信カーネルに渡す
4. 条件を満たさなければ DTB なしとして x0 = 0 で起動する (QEMU の `-kernel` 単体起動など)

将来、progA が DTB にブート引数 (`/chosen/bootargs`) を注入する余地も残る (§8.5)。

### 6.5 例外レベル

- 実機 (armstub8 経由): core0 は **EL2** で `kernel8.img` に入る
- QEMU `-M raspi3b -kernel`: **EL3** で入る (EL3 が実装されているため)

実機と QEMU で受信側カーネルの前提が変わると混乱するため、
**progA は EL3 で起動した場合に EL2 へドロップしてから以降を実行する**
(`SCR_EL3` に NS/RW/HCE を設定、`SPSR_EL3` = EL2h + DAIF マスク、`ELR_EL3` に続き先、`eret`)。
EL1 で起動した場合は昇格できないのでそのまま続行し、banner にその旨を出す。

### 6.6 例外ハンドラ

v1 では設置しない (ベクタテーブルなし)。
転送中に同期例外が起きるようなバグはそもそも致命的であり、ハングして分かればよい。
デバッグ性を上げたい場合は §8.5 のオプションとする。

### 6.7 UART ドライバ (PL011)

レジスタ (ベース = ペリフェラルベース + `0x0020_1000`):

| オフセット | 名前 | 用途 |
|---|---|---|
| `0x00` | DR | データ。read 時 bit8-11 にエラーフラグ (BE/PE/FE/OE) |
| `0x18` | FR | bit3 BUSY, bit4 RXFE, bit5 TXFF |
| `0x24` | IBRD | 整数分周 |
| `0x28` | FBRD | 小数分周 |
| `0x2C` | LCRH | bit4 FEN, bit5-6 WLEN(=0b11 で 8bit) |
| `0x30` | CR | bit0 UARTEN, bit8 TXE, bit9 RXE |
| `0x38` | IMSC | 割り込みマスク (全マスク) |
| `0x44` | ICR | 割り込みクリア |

- UARTCLK は firmware 既定の **48MHz** 前提。
  115200 → IBRD=26, FBRD=3 / 921600 → IBRD=3, FBRD=16 / 1500000 → IBRD=2, FBRD=0
- 初期化手順: CR=0 で停止 → GPIO ALT0 + プル解除 → ICR=0x7FF → IBRD/FBRD → LCRH (FIFO有効, 8N1)
  → IMSC=0x7FF (全マスク) → CR = UARTEN|TXE|RXE
- **割り込み・DMA は使わない (ポーリングのみ)**。
  115200 では 1 バイト 87µs、16 段 FIFO で 1.4ms の猶予があり、余裕がある
- 受信時は DR の bit8-11 を必ず検査し、フレーミング/パリティ/オーバーランエラーの
  バイトは「破損」として扱い、当該ブロックを NAK する
- MMU 無効のため MMIO アクセスは自然に Device-nGnRnE 扱い。
  それでも `read_volatile`/`write_volatile` を使い、必要箇所で `dsb` を入れる

### 6.8 出力メッセージ仕様

progB がパースでき、かつ人間も読める形式にする。プレフィクス `chainboot:` で始まる行を機械可読とする。

```
chainboot: rpi-chainboot 0.1.0 board=bcm2837 periph=0x3f000000 el=2 dtb=0x02100000
chainboot: ready proto=ymodem-1k dst=0x00080000 max=0x01f80000 baud=115200
CCCCC                                            ← 3 秒周期の 'C'
chainboot: recv name=kernel8.img size=27512 crc32=0x1a2b3c4d
chainboot: boot dst=0x00080000 x0=0x02100000
```

エラー時:

```
chainboot: error stage=block0 reason=size-too-large size=99999999 max=32505856
chainboot: ready proto=ymodem-1k ...                  ← 待機状態に戻る
```

**転送中 (block0 受信開始〜バッチ終了まで) は一切テキストを出力しない。**
送信側のストリームを汚染するため。

### 6.9 モジュール構成

ブートローダーなので実装量を最小に保つ。機種判定・DTB 退避・ジャンプは
それぞれ 10〜20 行なので独立モジュールにはせず `main.rs` に置く。

```
chainboot/
├── build.rs            # link.ld を rustc-link-arg で渡す
├── link.ld
└── src/
    ├── main.rs         # chainboot_main, 機種判定, DTB 退避, 受信ループ, ジャンプ
    ├── boot.rs         # _start (global_asm!): core0 選別, EL3→EL2, 自己再配置
    ├── uart.rs         # PL011 ドライバ + fmt::Write
    ├── cardputer.rs    # CardputerZero 判定と Grove UART 有効化 (§5.5)
    ├── mbox.rs         # VideoCore mailbox (property チャネル, 1 タグ/呼び出し)
    ├── i2c.rs          # BSC (I2C マスタ) ポーリングでレジスタ読み書き
    ├── gpio.rs         # GPFSEL / GPSET / GPCLR (プル設定は扱わない)
    ├── time.rs         # CNTPCT_EL0 による時刻・期限・ビジーウェイト
    ├── mmio.rs         # volatile なレジスタ読み書き
    ├── ymodem.rs       # YMODEM-1K レシーバ
    └── crc.rs          # CRC16/XMODEM, CRC32/IEEE (テーブルなし)
```

ペリフェラルのドライバ (`mbox` / `i2c` / `gpio`) と基盤 (`time` / `mmio`) は、
将来の機能追加で再実装しないよう独立モジュールにしている。
progC とは共有しない方針 (D-12) は変えていない。

実測サイズ: `chainboot-kernel8.img` 12,184 バイト / `hello-kernel8.img` 3,939 バイト。

---

## 7. 転送プロトコル仕様

### 7.1 基本

- **YMODEM-1K (lrzsz `sb` 互換)**
- 1024 バイトブロック優先。残りが 128 バイト以下のとき送信側が 128 バイトブロックを使うことを許容
- CRC16/XMODEM (多項式 `0x1021`, 初期値 `0x0000`, ビッグエンディアンで 2 バイト送出)
- CHECKSUM (非 CRC) モードは**サポートしない** (受信側は `'C'` しか送らないため自然にそうなる)

制御文字:

| 記号 | 値 | 意味 |
|---|---|---|
| SOH | `0x01` | 128 バイトブロック開始 |
| STX | `0x02` | 1024 バイトブロック開始 |
| EOT | `0x04` | 転送終了 |
| ACK | `0x06` | 肯定応答 |
| NAK | `0x15` | 否定応答 / 再送要求 |
| CAN | `0x18` | 中断 (5 連送) |
| 'C' | `0x43` | CRC モードでの受信準備完了 |

ブロック形式:

```
 [SOH|STX] [seq] [255-seq] [data 128 or 1024] [crc_hi] [crc_lo]
```

### 7.2 シーケンス

```
   progA (受信)                               progB / sb (送信)
        │                                            │
        │ ──── 'C' (3秒周期, 無限に繰り返す) ────────► │   ★ハンドシェイク前半
        │                                            │
        │ ◄─── SOH 00 FF "kernel8.img\0 27512 ..." CRC │   ★ハンドシェイク後半
        │      (block0: ファイル名 + 10進サイズ)        │
        │ ──── ACK ─────────────────────────────────► │
        │ ──── 'C' ─────────────────────────────────► │
        │                                            │
        │ ◄─── STX 01 FE <1024B> CRC ─────────────── │
        │ ──── ACK ─────────────────────────────────► │
        │ ◄─── STX 02 FD <1024B> CRC ─────────────── │
        │ ──── ACK ─────────────────────────────────► │
        │            ... (size を満たすまで)            │
        │                                            │
        │ ◄─── EOT ───────────────────────────────── │
        │ ──── NAK ─────────────────────────────────► │   (古典的二段 EOT)
        │ ◄─── EOT ───────────────────────────────── │
        │ ──── ACK ─────────────────────────────────► │   ★完了確認①
        │ ──── 'C' ─────────────────────────────────► │
        │ ◄─── SOH 00 FF <全0 128B> CRC ──────────── │   (終端 block0)
        │ ──── ACK ─────────────────────────────────► │   ★完了確認②
        │                                            │
        │ ──── "chainboot: recv size=.. crc32=.." ──► │   ★完了確認③
        │ ◄─── (500ms 無応答) ──────────────────────  │   progB: CRC 一致 → 何もしない
        │                                            │   CRC 不一致 → 'A' 送出
        └─► jump 0x80000                              │
```

### 7.3 受信側のパラメータ

| 項目 | 値 | 備考 |
|---|---|---|
| `'C'` 送出間隔 | 3 秒 | 無限に継続 (タイムアウトなし) |
| ブロック内バイト間タイムアウト | 1 秒 | 超過で NAK |
| ブロック待ちタイムアウト | 10 秒 | 超過で NAK 再送、最大 10 回で CAN → 待機状態へ |
| 同一ブロックの再送許容回数 | 10 | |
| 受信サイズ上限 | `0x01F8_0000` (31MiB) | block0 の size で事前チェック |
| ブロック番号 | 重複 (直前と同一) は ACK して破棄、それ以外の不整合は CAN 中断 | |

**progA 側にウォッチドッグは置かず、待機は無限**とする
(電源を入れてから転送するまでの時間は人間の都合で決まるため)。

### 7.4 上乗せ確認レイヤ

- progA は受信完了後、**block0 の size で指定された正確なバイト数**に対して
  CRC32 (IEEE 802.3, 反転, 初期値 `0xFFFF_FFFF`) を計算し `chainboot: recv` 行に出力する
  (YMODEM のパディング分は除外される。これが XMODEM ではなく YMODEM を選ぶ実利)
- progB は自分が送ったファイルの CRC32 と突き合わせ、
  - 一致 → 何も送らない → progA は 500ms 後にジャンプ
  - 不一致 → `'A'` (0x41) を送る → progA はジャンプせず待機状態に戻り理由を出力
- minicom 等の汎用モニタでは誰も `'A'` を送らないので必ずジャンプする (互換性が壊れない)

### 7.5 汎用モニタでの手順 (minicom の例)

```bash
sudo apt install minicom lrzsz
minicom -D /dev/ttyUSB0 -b 115200
# Ctrl-A O → Serial port setup → F: Hardware Flow Control = No
#                                G: Software Flow Control = No
# Pi の電源を入れると banner と CCCC が見える
# Ctrl-A S → ymodem → ファイル選択 → 転送
# 転送完了後そのままターミナルとして受信カーネルの出力が見える
```

---

## 8. progB 設計

### 8.1 CLI

```
chainboot-send [OPTIONS] <IMAGE>

  -p, --port <PATH>      シリアルポート (既定: 自動検出、候補が 1 つでなければエラー)
  -b, --baud <RATE>      ボーレート (既定: 115200)
  -m, --monitor          転送後にシリアルモニタへ移行 (既定: 有効)
      --no-monitor       転送後に終了
  -w, --wait             progA の banner を検出するまで待つ (電源投入待ち)
      --timeout <SEC>    転送開始待ちのタイムアウト (既定: 60)
      --no-verify        CRC32 照合を行わない
  -v, --verbose          プロトコルのトレース出力
```

### 8.2 動作

1. ポートを開く (8N1, フロー制御なし, 読み取りタイムアウト 100ms)
2. `--wait` 指定時は `chainboot: ready` 行を待つ。非指定時は即座に次へ
3. `'C'` を待つ (タイムアウトまで)。`'C'` 受信 = progA 存在確認
4. YMODEM-1K で送信。ファイル名は入力ファイルの basename、サイズは実バイト数
5. 完了後 `chainboot: recv ... crc32=` 行を待ち、ローカル CRC32 と照合
   - 不一致 → `'A'` を送出し、エラー終了 (exit code 1)
6. `--monitor` ならターミナルモードへ (tty raw, ローカルエコーなし)
   - 終了キー: `Ctrl-]` (progA/カーネルに `Ctrl-]` を渡したい場合は 2 回押し)

### 8.3 モジュール構成

```
chainboot-send/
└── src/
    ├── main.rs      # CLI (clap), ポート検出, CRC32 照合
    ├── wire.rs      # YMODEM-1K センダ + CRC
    └── term.rs      # raw tty モニタ (受信スレッド + 送信ループ)
```

依存: `clap`, `serialport` (`default-features = false` で libudev を避ける),
`crossterm`, `anyhow`。

---

## 9. progC 設計

受信・起動が成功したことを目視確認するための最小カーネル。

- リンクアドレス `0x0008_0000` (progA が渡す通常のカーネルとして振る舞う)
- 起動時に出力する内容:
  ```
  hello: progC alive
  hello: CurrentEL = 2
  hello: x0 (dtb)  = 0x02100000  magic=d00dfeed ok
  hello: MIDR_EL1  = 0x410fd034  (cortex-a53, bcm2837)
  hello: echo mode - type something
  ```
- その後 UART エコーループに入る (progB のモニタ機能が生きていることの確認も兼ねる)
- UART は progA と同じ初期化を自前で行う (progA の状態に依存しない)
- `uart.rs` / `board.rs` は progA と共有する (→ D-12)

---

## 10. ビルドとリポジトリ構成

### 10.1 ディレクトリ

```
rpi-chainboot/
├── Cargo.toml          # workspace
├── Makefile
├── rust-toolchain.toml # stable 固定
├── docs/design.md      # 本書
├── chainboot/          # progA
├── chainboot-send/     # progB
├── hello/              # progC
└── chainboot-hal/      # (任意) progA/progC 共通の UART/board/crc  → D-12
```

### 10.2 ツールチェーン

- **stable Rust** (nightly 不要)。`rustup target add aarch64-unknown-none`
- `build-std` 不要 (`core` のプリビルドが配布されている)
- リンカは rust-lld (ターゲット既定)。リンカスクリプトは各クレートの `build.rs` から渡す:
  ```rust
  println!("cargo:rustc-link-arg=-T{}/link.ld", env!("CARGO_MANIFEST_DIR"));
  println!("cargo:rerun-if-changed=link.ld");
  ```
  こうすることで `.cargo/config.toml` に `[build] target` を書かずに済み、
  **ホストクレート (progB) と同一 workspace に共存できる**
- フラットバイナリ化: `rust-objcopy` (cargo-binutils) または `llvm-objcopy` (llvm-tools コンポーネント)
  ```
  rust-objcopy -O binary target/aarch64-unknown-none/release/chainboot kernel8.img
  ```

### 10.3 Makefile ターゲット

| ターゲット | 内容 |
|---|---|
| `make chainboot` | progA ビルド → `out/chainboot-kernel8.img` |
| `make hello` | progC ビルド → `out/hello-kernel8.img` |
| `make send` | progB ビルド |
| `make run` | `hello` をビルドして progB で送信 + モニタ |
| `make qemu` | QEMU で progA を起動、pty を生成 |
| `make qemu-run` | QEMU の pty に対して progB で `hello` を送信 |
| `make sdcard` | SD に置くファイル一式を `out/boot/` に用意 |

---

## 11. テスト戦略

### 11.1 QEMU (CI で回す主戦場)

```bash
qemu-system-aarch64 -M raspi3b -kernel out/chainboot-kernel8.img -serial pty -display none
```

- **PL011 は `serial0`** (最初の `-serial`) に割り当たる (QEMU 10.x で確認済み、D-13 解決)
- QEMU の `-kernel` では DTB が渡らない (x0 = 0) ため、§6.4 のフォールバック経路が検証できる
- QEMU は **EL3** で起動するため、§6.5 の EL ドロップ経路も検証できる
- pty を progB に食わせて「転送 → progC 起動 → 期待文字列」まで自動テスト

### 11.2 ユニットテスト (ホスト上)

- CRC16/CRC32 の既知ベクタ
- YMODEM ステートマシンをホスト上でテスト (progA 側のレシーバを `#[cfg(test)]` で std ビルド)
- progA のレシーバ ↔ progB のセンダ をインメモリのパイプで結合テスト

### 11.3 相互運用テスト

- progB のセンダ ↔ lrzsz `rb` (受信) — progB が正しい YMODEM を喋ることの確認
- progA のレシーバ ↔ lrzsz `sb` (送信) — ホスト上で pty 越しに実施
- 実機 + minicom での手動テスト (リリース前チェックリスト)

### 11.4 実機テスト項目

- RPi3B / RPi4B それぞれで転送 → `hello` 起動
- 大きめのイメージ (1MiB, 8MiB) の転送
- 転送中にケーブルを抜く → CAN/タイムアウトで待機状態に戻り、再転送できる
- 連続 10 回転送しても状態が壊れない
- 転送後、受信カーネルから progA のメモリ領域を書き潰しても問題ない (もう使わないため)

---

## 12. 決定事項一覧

**すべて推奨案で確定済み** (2026-09-20)。以下は確定内容と根拠の記録。

### 12.1 確定 (当初の要回答項目)

| ID | 項目 | 選択肢 | 決定 |
|---|---|---|---|
| D-01 | 転送プロトコル | (a) YMODEM-1K 自前実装 (b) XMODEM-1K (c) ZMODEM (`zmodem2` crate) (d) 完全独自 | **(a)** — §3 参照 |
| D-02 | 受信先 | (a) `0x80000` に直接受信 (PIE 制約が不要になる) (b) 別バッファ → 再配置 | **(a)** — §6.1 参照。これにより当初要件の「受信対象は PIE」という制約を外せる |
| D-03 | progA の配置先 | `0x0200_0000` (32MiB) / `0x0800_0000` (128MiB) | **`0x0200_0000`** (受信上限 31MiB。512MB モデルでも安全) |
| D-04 | 機種判定 | (a) MIDR_EL1 主 + DTB 従 (b) DTB のみ (c) ビルド時 feature で機種別イメージ | **(a)** — QEMU/DTB 無しでも動く |
| D-05 | ボーレート | (a) 115200 固定 (b) 115200 既定 + banner 待機中の 1 文字コマンドで昇圧 (921600) | **(a)**。(b) は v1.1 (§14) |
| D-06 | クレート名 / 実行ファイル名 | 例: `chainboot` / `chainboot-send` / `hello` | **`chainboot` / `chainboot-send` / `hello`** で確定 |
| D-07 | ジャンプ前の最終確認 | (a) 即ジャンプ (b) progB の許可を待つ (c) **500ms だけ abort を待つ** | **(c)** — minicom 互換を壊さずに CRC 不一致を止められる |
| D-08 | 対象機種の v1 スコープ | RPi3 + RPi4 / + Zero 2W / + RPi5 | **RPi3 + RPi4 (+Zero2W は同一コードで自然対応)。RPi5 は対象外** |

### 12.2 確定 (推奨のまま採用)

| ID | 項目 | 決定 |
|---|---|---|
| D-09 | 例外レベル | EL3 起動時は EL2 へドロップしてから受信カーネルに渡す (§6.5) |
| D-10 | DTB | progA が `0x0210_0000` へ退避コピーし、そのアドレスを x0 で渡す (§6.4) |
| D-11 | MMU / キャッシュ | v1 では MMU 無効・D-cache 無効で動作。ジャンプ前に `ic iallu` のみ実施 |
| D-12 | コード共有 | **共有しない**。progC は progA と独立した検証対象であるべきで、共有クレートを挟むより UART 初期化を各自 30 行持つほうが小さい。progB も CRC を自前で持つ |
| D-13 | QEMU のシリアル割り当て | PL011 = `serial0`。Makefile に固定済み (§11.1) |
| D-14 | 割り込み / DMA | 使わない。ポーリングのみ (§6.7) |
| D-15 | 例外ベクタ | v1 では設置しない (§6.6) |
| D-16 | Rust エディション/toolchain | stable, edition 2024、`rust-toolchain.toml` で固定 |
| D-17 | ライセンス | MIT OR Apache-2.0 (Rust 慣例) |
| D-18 | 待機タイムアウト | 無し。progA は電源が入っている限り `'C'` を送り続ける |
| D-19 | 転送中のログ | 転送中は完全に無言。プレフィクス `chainboot:` の行のみ機械可読 (§6.8) |
| D-20 | 他コアの扱い | 触らない。firmware のスピンテーブルをそのまま引き継ぐ |

---

## 13. 未解決・要調査

| # | 内容 | 影響 |
|---|---|---|
| ~~R-01~~ | ~~QEMU raspi3b における PL011 の serial インデックス~~ | **解決: `serial0`** |
| R-02 | RPi4 の `disable-bt` 有無による GPIO14/15 の挙動差の実測 | 手順書 |
| R-03 | firmware が DTB を置くアドレス実測 (RPi3/RPi4 の最新 firmware) | `0x80000` 直書きの安全性の裏取り。DTB が `0x02000000` 付近に置かれた場合は progA の自己再配置が先に踏むため、その場合のみ `device_tree_address` の指定が要る (§6.4) |
| R-04 | `serialport` crate の Windows/macOS での挙動 | progB のクロスプラットフォーム性 |
| R-05 | RPi5 (BCM2712 + RP1) の UART と kernel イメージ名 (`kernel_2712.img`) の扱い | 将来対応 |
| R-06 | 921600bps での USB-TTL 変換チップ別の安定性 | D-05 (b) の実現性 |

---

## 14. 将来拡張 (v1 スコープ外)

- ボーレート昇圧 (D-05b) — 起動待機中に `'9'` を受け取ったら両者 921600 へ
- DTR/RTS による自動リセット (`--reset dtr`) — 電源を触らずに再転送
- ZMODEM 対応 (`--features zmodem`, `zmodem2` crate) — `sz` からも送れるように
- `/chosen/bootargs` への引数注入 — 転送時にコマンドラインを渡す
- SD 上の `default.img` へのフォールバック起動 (一定時間転送が無ければ起動)
- 受信イメージの署名検証 (現状は完全に無防備。物理アクセス前提なので v1 では不要)
- 例外ベクタとパニック時のレジスタダンプ
- RPi5 対応

---

## 参考

- [zmodem2 (docs.rs)](https://docs.rs/zmodem2) — `no_std`/heapless な ZMODEM 実装
- [lexxvir/zmodem (GitHub)](https://github.com/lexxvir/zmodem) — Pure Rust ZMODEM
- [xmodem (crates.io)](https://crates.io/crates/xmodem) — YMODEM/ZMODEM は非対応
- [rmodem (crates.io)](https://crates.io/crates/rmodem) — no_std XMODEM 系
- [Minicom serial comms with file transfer](https://www.scivision.dev/usb-serial-minicom/) — minicom + lrzsz の設定
- [Zmodem and minicom](http://andylinuxblog.blogspot.com/2014/10/zmodem-and-minicom.html) — 組み込みでの運用例
