<img src="assets/icon.svg" width="64" height="64" alt="">

# arf

速くて、途中で諦めない Rust フォーマッタです。rustfmt のスタイルを、一貫した線形時間の規則で実現します。

- **rustfmt とほぼ同じ結果**: rustfmt で整形済みの実在コード 35 万行（ripgrep、serde、regex、tokio）で、99.90% の行が一致します。
- **諦めない**: 長い文字列や途中のコメントが 1 つあっても、その周りを必ず整形します。rustfmt は文全体をそのまま残すことがあります。
- **速い**: 50 万行、1,091 ファイルの `--check` が 64 ms です（rustfmt は 1.7 秒）。入れ子が深くても遅くなりません。
- **壊さない**: 書き込む前に毎回、すべてのトークンとコメントが残っているかを照合します。
- **独立している**: rustc に依存せず、安定版の Rust だけでビルドできます。依存クレートはなく、wasm でも動きます。

## 使い方

```bash
cargo install --path .

arf format src/              # その場で書き換える
arf format --check src/      # 整形が必要なファイルを表示する（あれば終了コード 1）
arf format - < in.rs         # 標準入力から標準出力へ
arf format --edition 2021 --config max_width=120 src/
```

`mod foo;` はたどらず、渡されたものだけを整形します。

## 設定

`rustfmt.toml` / `.rustfmt.toml` を読みます。`--config` でも指定できます（`ignore` を除く）。名前と値は rustfmt と同じで、★は rustfmt では nightly 限定のものです。

| 設定 | 既定 | 内容 |
|---|---|---|
| `max_width`、`tab_spaces`、`hard_tabs` | 100、4、false | 行の幅と字下げ |
| `use_small_heuristics` | `Default` | 短い式を 1 行に置く基準。`Max` は幅に入る限り 1 行、`Off` は構造体と `if` を必ず開く |
| `newline_style` | `Auto` | 改行コード。`Unix`、`Windows`、`Native` |
| `ignore` ★ | なし | 整形しないファイル。`.gitignore` と同じ書き方（`*` `?` `**` `!`） |
| `group_imports` ★ | `Preserve` | `StdExternalCrate` は `use` を標準・外部・自クレートに分ける。`One` は 1 つに集める |
| `imports_granularity` ★ | `Preserve` | `use` をまとめる単位。`Crate`、`Module`、`Item`、`One` |
| `use_field_init_shorthand` | false | `S { a: a }` を `S { a }` にする |
| `format_code_in_doc_comments` ★ | false | doc コメントの中のコードも整形する |
| `edition`、`style_edition` | 下記 | 構文と、スタイルの版 |

edition は `--edition`、`Cargo.toml`（ワークスペースの継承を含む）、`rustfmt.toml` の順に見て、どこにもなければ 2024 です。

## 例

rustfmt 1.100.1 は、次のコードの空白を何も直しません。

```rust
fn build() -> Command {
    Command::new("arf").about("A formatter that keeps going even when a single string literal is much longer than the line width").arg(Arg::new("check")   .long("check"))
}
```

arf の結果:

```rust
fn build() -> Command {
    Command::new("arf")
        .about(
            "A formatter that keeps going even when a single string literal is much longer than the line width",
        )
        .arg(Arg::new("check").long("check"))
}
```

ほかの違いは [tests/better](tests/better) と、[設計文書の 3.8](docs/design.md) にあります。

## 速さ

Apple M4 で `bench/run.py` を動かした中央値です。

| | arf | rustfmt | |
|---|---|---|---|
| `fn main() { return; }` だけの 1 ファイル | 3.1 ms | 19.7 ms | 6 倍 |
| 約 500 行の 1 ファイル | 3.8 ms | 21.8 ms | 6 倍 |
| 約 10 万行の 1 ファイル | 78 ms | 414 ms | 5 倍 |
| 1,091 ファイル（50 万行）の `--check` | 64 ms | 1,702 ms | 26 倍 |
| 2,000 個のメソッドチェーン | 5.6 ms | 337 ms | 60 倍 |
| 500 段の関数呼び出し | 3.9 ms | 30 秒で打ち切り | |

rustfmt は 1 スレッド、arf はファイル単位で並列です。

## 開発

```bash
cargo build --release
tests/run.py --arf target/release/arf --no-corpus   # 手早い確認
demo/build.sh && node demo/check.mjs                # wasm 版
```

すべてのテストには、基準の rustfmt と外部のコードが要ります。手順は [docs/testing.md](docs/testing.md) にあります。

- [docs/design.md](docs/design.md): 構文解析とアルゴリズム
- [docs/testing.md](docs/testing.md): CLI の契約、テスト、ベンチマーク
- [docs/language.md](docs/language.md): 実装言語の調査
