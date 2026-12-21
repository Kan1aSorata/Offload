# Offload 開発ドキュメント

[English](DEVELOPMENT.md) · [简体中文](DEVELOPMENT.zh-CN.md) · 日本語

メニューバー常駐型の macOS ユーティリティ。`DCIM` を含むメモリーカードを挿入すると、写真・動画を指定の SSD に差分バックアップし、`年/月/日` 構成で整理、1 ファイルずつ `xxh3-128` 検証を行ったうえでカードを自動取り出しします。

- **軽量**：常駐メモリ約 50 MB 以内（デバッグビルド実測 48 MB）、Dock アイコンなし
- **完全自動**：カードを挿したあとはクリック不要
- **高速**：読み書きパイプライン＋8 MB チャンクにより、総所要時間はほぼ `max(読込, 書込)`
- **安全**：元カードは読み取り専用；`F_NOCACHE` で保存先ディスクから読み戻して検証；`.offload-part`＋アトミックリネーム；検証通過まで絶対に取り出さない
- **3 言語対応**：UI・メニューバー・システム通知・macOS 権限ダイアログを日本語・簡体字中国語・英語でサポート

## プロジェクト構成

```text
Offload/
├── crates/core/              # Tauri 非依存の純 Rust コアライブラリ
│   ├── platform/mod.rs       # VolumeWatcher / Ejector トレイト、ボリューム情報、F_NOCACHE
│   ├── platform/macos.rs     # DiskArbitration 監視、diskutil 取り出し、IOPMAssertion
│   ├── platform/windows.rs   # Windows 向け予約スタブ
│   ├── i18n.rs               # 言語・ロケール解決（CFLocaleCopyPreferredLanguages + 環境変数）
│   ├── detector.rs           # カード判定（DCIM あり・/ 以外・保存先以外）、デバウンス、UUID / フォールバック ID
│   ├── planner.rs            # スキャン、EXIF 日付、サイドカーグループ化、スキップ/リネーム、空き容量チェック
│   ├── layout.rs             # フォルダテンプレートの解析・検証・展開
│   ├── copier.rs             # コピー同時ハッシュ、読み戻し検証、アトミックリネーム
│   ├── manifest.rs           # SQLite 差分レコードとジョブ履歴
│   ├── job.rs                # ジョブキュー・ステートマシン・多言語システム通知
│   ├── progress.rs           # 状態スナップショット、3 秒移動平均速度、一時停止/キャンセル
│   └── service.rs            # watcher → detector → runner の接続
├── crates/cli/               # デバッグ用 CLI：offload-cli watch | plan | copy | backup | volumes
├── src-tauri/                # トレイ、ウィンドウ、通知、コマンド、10 Hz イベント橋渡し、.lproj ローカライズ
├── ui/                       # ポップオーバー・設定・初期設定ガイド（Svelte 5 + i18n.ts）
└── scripts/gen_icons.py      # アプリアイコンおよびメニューバー用テンプレートアイコン生成
```

ステートマシン：`Detected → Scanning → Copying → Verifying → Ejecting → Done`。エラー時は `Failed(reason)`、保存先ドライブ未接続時は `WaitingForTarget` に入り、接続後に自動再開します。

## 開発環境のセットアップ

Rust（stable）、Node.js・pnpm、Xcode Command Line Tools が必要です。

```bash
pnpm install
```

```bash
pnpm tauri dev
```

UI だけを調整する場合は、モック IPC を使って通常ブラウザでプレビューできます（Rust 不要）：

```bash
pnpm dev
```

`http://localhost:1420/?state=copying#/popover` を開きます。`state` には `idle`、`scanning`、`copying`、`checking`、`syncing`、`paused`、`done`、`nonew`、`nospace`、`verify`、`removed`、`waiting`、`notarget` を指定可能。`#/popover` を `#/settings` や `#/onboarding` に変更すると別ウィンドウを確認でき、`&density=compact|standard|detailed` で情報量、`&lang=ja|zh|en` で任意の言語をプレビューできます。

テストおよび型チェック：

```bash
cargo test --workspace
```

```bash
pnpm check
```

## リリース

自動カード読み込みや `diskutil` による取り出しは App Sandbox と両立しないため、Mac App Store ではなく Developer ID 署名＋Apple 公証を行い、GitHub Releases で配布します。手動ビルドにはキーチェーン内の `Developer ID Application` 証明書と `asc` CLI（`brew install asc`）が必要です。

1. 署名済みユニバーサル `.app` をビルド（Hardened Runtime は Tauri 既定で有効）：

```bash
APPLE_SIGNING_IDENTITY="Developer ID Application: FENGYU HE (6HBNF3C945)" pnpm tauri build --target universal-apple-darwin --bundles app
```

2. zip 化して公証に提出し、通過後に `.app` へステープル：

```bash
ditto -c -k --keepParent target/universal-apple-darwin/release/bundle/macos/Offload.app Offload-app.zip
```

```bash
asc notarization submit --file Offload-app.zip --wait --timeout 2h
```

```bash
asc notarization staple --file target/universal-apple-darwin/release/bundle/macos/Offload.app --confirm
```

3. ステープル済み `.app` と `/Applications` シンボリックリンクから DMG（`hdiutil create -format UDZO`）を作成し、`codesign --timestamp` で署名後に DMG も公証・ステープルします。これにより、DMG から「アプリケーション」へドラッグしたあとのオフライン起動でも Gatekeeper を通過します。

チーム初回の公証は 1 時間以上かかることがあります。タイムアウトした場合は再提出せず `asc notarization status --id <ID>` で状況を確認してください。

### 自動リリース（GitHub Actions）

`v*` タグをプッシュすると `.github/workflows/release.yml` が macOS / Windows を並列ビルドし、まとめて GitHub Releases に公開します：

- **macOS**：ユニバーサルビルド・署名・公証を行い `Offload.dmg` を生成
- **Windows**：x64 NSIS インストーラーをビルドし、**SignPath Foundation** で署名（設定時）して `Offload-Setup.exe` を生成
- **アプリ内自動アップデート**：公証済み `Offload.app.tar.gz` と署名済み `Offload-Setup.exe` に Tauri 署名を付与し、`latest.json` を公開

通常のプッシュおよび PR では `.github/workflows/ci.yml` が `macos-latest` と `windows-latest` の両方でテストと型チェックを実行します。

**初回設定（macOS）**：GitHub リポジトリの **Settings › Secrets and variables › Actions** に以下 5 つの Repository secrets を登録します。

| 名前 | 内容 |
| --- | --- |
| `APPLE_CERTIFICATE` | `Developer ID Application` 証明書から書き出した `.p12` の base64 文字列 |
| `APPLE_CERTIFICATE_PASSWORD` | `.p12` 書き出し時に設定したパスワード |
| `APPLE_API_KEY_ID` | App Store Connect API キーの Key ID |
| `APPLE_API_ISSUER` | App Store Connect API の Issuer ID |
| `APPLE_API_KEY` | ダウンロードした `AuthKey_<KeyID>.p8` の全文 |

1. **証明書**：「キーチェーンアクセス」›「自分の証明書」で `Developer ID Application: …` を右クリック → パスワード付きで `.p12` に書き出し、`base64 -i cert.p12 | pbcopy` の結果を `APPLE_CERTIFICATE` に貼り付けます。
2. **公証キー**：App Store Connect › ユーザとアクセス › 統合 › App Store Connect API でキーを生成（役割は「Developer」で十分）、Key ID と Issuer ID を控え、`.p8`（1 回のみダウンロード可能）を取得し、`pbcopy < AuthKey_XXXX.p8` の結果を `APPLE_API_KEY` に貼り付けます。

**初回設定（Windows — SignPath Foundation）**：GitHub リポジトリの **Settings › Secrets and variables › Actions** に以下を登録します。

| 名前 | 種別 | 内容 |
| --- | --- | --- |
| `SIGNPATH_API_TOKEN` | Secret | SignPath で `Submitter` 権限を持つ CI ユーザーの API Token |
| `SIGNPATH_ORGANIZATION_ID` | Variable（または Secret） | SignPath の Organization ID |
| `SIGNPATH_PROJECT_SLUG` | Variable（任意） | SignPath の Project slug（既定値 `offload`） |
| `SIGNPATH_SIGNING_POLICY_SLUG` | Variable（任意） | Signing Policy slug（既定値 `release-signing`） |
| `SIGNPATH_ARTIFACT_CONFIGURATION_SLUG` | Variable（任意） | Artifact Configuration slug（既定はプロジェクトのデフォルト） |

1. [signpath.org/apply](https://signpath.org/apply) から無料オープンソース枠を申請します（OSI 準拠 `LICENSE`、インストーラーの公開済みリリース、MFA 有効化、`README.md` への **Code signing policy** 記載が必要）。
2. 承認後、[SignPath GitHub App](https://github.com/apps/signpath) をリポジトリにインストールし、SignPath 側で Trusted Build System に `GitHub.com` を紐付けます。
3. SignPath の Artifact Configuration でアップロードされた ZIP 内の `Offload-Setup.exe` に対する Authenticode 署名（および `ProductName = Offload` のメタデータ制限）を設定します。
4. `release.yml` は `SIGNPATH_API_TOKEN` と `SIGNPATH_ORGANIZATION_ID` の両方が設定されている場合に SignPath へ署名リクエストを送信し、最大 30 分間手動承認を待機したうえで `signtool verify /pa /v` で検証します。両方未設定の場合は警告を出して未署名ビルドを生成し、片方のみ設定されている場合はエラー終了します。

**初回設定（アプリ内自動アップデート）**：GitHub リポジトリの **Settings › Secrets and variables › Actions** に以下を登録します（対応する公開鍵は `src-tauri/tauri.conf.json` に設定済みです）：

| 名前 | 内容 |
| --- | --- |
| `TAURI_SIGNING_PRIVATE_KEY` | Tauri アップデータ秘密鍵ファイルの内容（`pnpm tauri signer generate` で生成） |
| `TAURI_SIGNING_PRIVATE_KEY_PASSWORD` | 秘密鍵のパスワード（パスワードなしで生成した場合は不要） |

`TAURI_SIGNING_PRIVATE_KEY` を設定すると、`release.yml` が macOS 公証後・Windows SignPath 署名後の成果物へ `--app-version` 付きで署名し、`latest.json` を生成してアップロードします。

**新バージョンのリリース手順**：

1. `Cargo.toml`（`[workspace.package]`）・`package.json`・`src-tauri/tauri.conf.json` のバージョンを更新し、`cargo update -w` で `Cargo.lock` を同期して `main` にマージします。
2. `main` 上でバージョンと一致するタグを打ってプッシュします：

```bash
git checkout main && git pull
git tag v0.3.0 && git push origin v0.3.0
```

3. リポジトリの Actions タブで進捗を確認します。完了すると自動生成されたリリースノート付きで Release が公開されます（公開後に編集可能）。

タグとバージョンの不一致、テスト失敗、または公証失敗時は公開されません。公証失敗の理由はワークフローログに出力されます。

## CLI デバッグツール

```bash
cargo run -p offload-cli -- watch
```

すべてのディスクイベントについて UUID・パス・BSD 名・DCIM の有無を出力します。ドック着脱・スリープ復帰・複数カード同時挿入の検証に便利です。

```bash
cargo run -p offload-cli -- plan /Volumes/EOS_DIGITAL "/Volumes/Photos SSD/Cards" -v
```

コピーを実行せず、日付取得元（EXIF / mtime）・保存先パス・スキップ・リネーム予定のみを表示します。`--proxies` を付けるとプロキシファイルも対象になります。

```bash
cargo run --release -p offload-cli -- copy <コピー元> <コピー先>
```

単一ファイルのコピーと読み戻し検証を行い、スループットを表示します。Ctrl-C で中断しても `.offload-part` は自動で削除されます。

```bash
cargo run -p offload-cli -- backup /Volumes/EOS_DIGITAL "/Volumes/Photos SSD/Cards" --eject
```

カード 1 枚に対して一連のバックアップを実行します（既定でアプリの manifest を使用；テスト用 DB は `--manifest` で指定可能）。

## 整理・差分バックアップのルール

- 既定の保存先パスは `<ルート>/YYYY/MM/DD/<元のファイル名>`。設定から `カメラ/年/月/日`、`カード名/年/月/日`、`年/月/日/カメラ`、`年/月/日/カード名`、またはカスタムテンプレート（`crates/core/src/layout.rs`）を選べます。
  - テンプレートは `/` で階層を区切り、`{year}` `{month}` `{day}` `{date}`（2026-10-20）`{camera}`（EXIF 機種名）`{card}`（ボリューム名）を任意の文字列と混在できます（例：`{year}/{date} {camera}`）。
  - 動画など EXIF 機種名のないファイルは、同じカード内で最も多い機種名を使用し、存在しない場合は現在の言語のフォールバック名（例：`不明なカメラ`）を使います。
  - フォルダ構成を変更しても、すでにバックアップ済みのファイルは manifest によりスキップされ再コピーされません。新しいファイルのみ新構成に入ります。
  - CLI：`--layout date|camera|card|date-camera|date-card` または `--template "{year}/{month}/{day}/{camera}"`。
- 写真は EXIF `DateTimeOriginal`（CR3 / HEIF 対応）、動画や EXIF なしファイルは `mtime` を使用します。
- サイドカーファイル（`XMP`・`THM`・`XML`・`LRF`）は同名の主ファイルに追従します（Sony `C0001.MP4` ↔ `C0001M01.XML` も対応）。
- manifest に記録があり保存先ファイルが存在 → スキップ；保存先に同名・同サイズかつ先頭/末尾 64 KB が一致するファイルが存在 → スキップして manifest に補記；それ以外はグループ全体に `_1`・`_2`… を付与（同一機種の複数ボディによる同名・同サイズ非圧縮 RAW の誤判定を防止）。
- `DCIM` 配下の全ファイルおよび他ディレクトリの既知メディア（`PRIVATE/M4ROOT/CLIP` 等）をスキャンし、`._*`・`.Spotlight-V100`・`.Trashes`・`.fseventsd` は無視します。
- カメラの管理ファイルやサムネイルは除外：Canon `DCIM/CANONMSC`、Sony `THMBNL`・`MEDIAPRO.XML`・`CUEUP.XML`。
- プロキシファイル（DJI `.LRF`、GoPro / Insta360 `.LRV`、Sony `PRIVATE/M4ROOT/SUB`）は既定で除外され、設定から有効化できます。
- 複数カードは順次キュー処理されます。保存先ドライブ未接続時は全カードが待機し、接続後に挿入順で再開します。「再試行」は失敗したカードをすべて再キューします。

## データ保存場所

| 内容 | パス |
| --- | --- |
| 設定 | `~/Library/Application Support/app.offload.desktop/settings.json` |
| 差分データベース | `~/Library/Application Support/Offload/manifest.db` |

## 権限と既知の事項

- 初回のカード読み込み時に macOS の「リムーバブルボリューム」権限が求められます（`NSRemovableVolumesUsageDescription`、`src-tauri/lproj/*.lproj/InfoPlist.strings` に 3 言語定義済み）。開発中はターミナルアプリに権限が紐付きますが正常な動作です。
- 「イメージキャプチャ」でカードの「このカメラを接続時に開くアプリケーション」を「割り当てなし」にしておくと、「写真」アプリとの競合を防げます。
- 取り出しは `diskutil eject` を使用し、使用中の場合は 1・2・4 秒のバックオフで再試行し、占有プロセスを通知に表示します。
- Windows 版は `VolumeWatcher` / `Ejector` トレイトのみ予約されており、未実装です。
