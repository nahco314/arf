# テストとベンチマーク

実装言語にも内部構造にも依存しないように、すべて `arf` コマンドを外から呼んで確かめます。必要なものは Python 3.11 以降と、基準になる rustfmt です。

```bash
rustup toolchain install 1.100.1 --profile minimal -c rustfmt   # 基準の rustfmt（既定は変えない）
tests/corpus.py                                                 # 外部コーパスを取得（tests/.cache、約 70MB）

tests/run.py --arf ./arf                 # 全部門
tests/run.py --arf ./arf better cli      # 部門を選ぶ
tests/run.py --arf ./arf --no-corpus     # リポジトリ内のケースだけ。rustfmt もコーパスも不要
tests/run.py --arf ./arf --filter long_string --show 20
tests/run.py oracle                      # 期待値そのものを基準 rustfmt と照合（arf は不要）
tests/selfcheck.py                       # スイートが壊れた実装を見逃さないことの確認
bench/run.py --arf ./arf                 # ベンチマーク
```

対象は `--arf`、環境変数 `ARF`、`PATH` の `arf` の順に探します。基準の rustfmt は環境変数 `RUSTFMT` で差し替えられますが、バージョンが違えば止まります。

## CLI の契約

```
arf format [--check] [--edition E] [--style-edition E] [--config KEY=VALUE,...] <PATH>...
arf format [同上] -
```

| 項目 | 決まり |
|---|---|
| ファイル | その場で書き換え、標準出力には何も出さない。整形済みなら触らない（mtime も変えない）。権限を保つ |
| ディレクトリ | 再帰的に `*.rs` を整形する。`target` と、`.` で始まるものは飛ばす |
| `mod foo;` | たどらない。整形するのは指定されたものだけ（rustfmt と違う点） |
| `-` | 標準入力を整形して標準出力に出す。ほかのパスとは併用できない |
| `--check` | 書き換えない。整形が必要なファイルのパスを 1 行ずつ標準出力に出す。`-` のときは何も出さない |
| 終了コード | `0` 成功、`1` `--check` で整形が必要、`2` エラー（構文、入出力、使い方）。`2` が `1` に優先する |
| 構文エラー | 入力を一切変えず、stderr に `パス:行:桁: 説明` を出す（標準入力なら `<stdin>`）。標準出力は空。残りのファイルは続ける |
| UTF-8 でない入力 | 構文エラーと同じ扱い |
| edition | コマンドライン、最も近い `Cargo.toml`、設定ファイルの順（`cargo fmt` と同じ優先順位）。どこにもなければ 2024。style edition の省略時は edition と同じ |
| 設定 | README の表のもの。意味と既定値は rustfmt と同じで、違いは設計文書の 3.9 |
| `ignore` | 設定ファイルだけで指定する。当てはまるファイルは、直接渡されても黙って飛ばす |
| 設定ファイル | 対象から親へたどって最初に見つかった `rustfmt.toml` / `.rustfmt.toml`（標準入力ならカレントから）。コマンドラインが優先 |
| 未知の設定 | コマンドラインではエラー、設定ファイルでは警告して無視。値が arf の動作と同じなら警告しない |
| 改行コード | CRLF のファイルは CRLF のまま。BOM は取り除く |

`tests/cli/contract.py` が 1 項目ずつ確かめます。

## 部門

| 部門 | 確かめること | 失敗の条件 |
|---|---|---|
| `cli` | 上の契約 | 1 件でも違反 |
| `safety` | 整形しても内容が変わらず、結果が安定していること | 1 件でも違反 |
| `better` | rustfmt の結果が最善でないケースで、期待値どおりになること | 1 件でも不一致 |
| `parity` | rustfmt にどれだけ近いか | 行一致率が下限未満 |

### safety

実在コード、その改行を崩したもの、rustfmt 自身のテストのすべてについて、次を確かめます。

- 構文として正しい入力を受理する
- トークンの列とコメントが保存される。カンマ、セミコロン、括弧の増減、`use` / `mod` の並べ替え、`derive` の統合など、rustfmt の規則が行う変更は許す
- 出力をもう一度整形しても変わらない

判定には `tests/lib/rustlex.py` の小さな字句解析器を使います。カンマや括弧の増減は無視するため、そこだけを壊す変更（`(a + b) * c` の括弧を外すなど）は safety では見つけられません。

### better

`tests/better/<名前>/` に次を置きます。

- `input.rs`、`expected.rs`（arf の期待値）、`rustfmt.rs`（基準 rustfmt の実際の出力）
- `case.toml`: `principle`（どの原則によるか）、`reason`、設定、出典
- `case.toml` の `[witness]`（任意）: 期待値の裏付け。rustfmt がつまずく原因を取り除く置換で、置換後の入力を rustfmt に通すと、置換後の期待値と一致しなければならない。「長い文字列を短くすれば rustfmt も同じ形にする」ことを示し、期待値が好みでないことを保証する

原則は `tests/better/principles.toml` にあり、**そこにない理由で rustfmt と違う結果を期待値にはできません**。

1. `keep-content`: コメントもトークンも消さず、動かして意味を変えない
2. `never-give-up`: 正しいコードは必ず整形する。整形できない部分があってもその周りは整形し、結果は入力の空白に左右されない
3. `fit-width`: 幅に収まる配置があるなら、はみ出す配置を選ばない
4. `comments-stay-inline`: 行内コメントを足しても、足す前と同じ場所で折る
5. `outside-in`: 収まらないときは構文の外側から順に割り、外側で足りれば内側は開かない

`input.rs` だけでなく、空白を乱した入力、期待値そのもの、（内容が失われていなければ）rustfmt の出力からも、同じ期待値になることを求めます。

### parity

arf は rustfmt の貪欲な判断を完全には再現しません。どれだけ近いかを測り、違いを把握しておくための部門です。

**主指標**は、実在コードを基準 rustfmt で整形したものを入力とした行一致率です。「rustfmt を使っているプロジェクトが arf に乗り換えたとき、どれだけ差分が出るか」に当たります。**参考指標**として、改行を崩した入力を両者に整形させたときの一致率も出します。

行一致率の計算:

- rustfmt の出力と arf の出力を行単位で比べ（Python の `difflib`）、一致した行と、連続する差分の塊に分ける
- 数えるのは空白だけの行を除いた行数
- 塊の大きさ = max(rustfmt 側の行数, arf 側の行数)。空行だけの違いは 1 行と数える
- **一致率 = 一致した行数 ÷（一致した行数 + 塊の大きさの合計）**。全体の値は、ファイルごとの率の平均ではなく行数の合計から求める
- arf がエラーになったファイルは、全行が不一致

合格の下限は `tests/parity/targets.toml` の `min_line_match`（最初の目標は 99%）で、`--min-match` で一時的に変えられます。比べるのは**生の値**です。登録を増やしても合格しやすくはなりません。

**差分の分類。** `tests/parity/deviations.toml` に、差分の塊の分類を登録します。

```toml
[[deviation]]
kind = "intended"            # intended（意図した違い）か fix（直すべき違い）
principle = "outside-in"     # intended では必須
reason = "型を次の行へ送れば収まる"
rustfmt_re = 'const \w+: \w+<\n.*\n> = \w+;'   # 塊の rustfmt 側。固定文字列なら rustfmt
arf_re = 'const \w+:\n    \w+<\w+> = \w+;'     # 塊の arf 側。固定文字列なら arf
# file = "ripgrep/crates/…"  # 省略するとすべてのファイル
```

塊は共通の字下げを除いてから全体を照合します。結果には生の一致率と、意図した違いを一致とみなした「分類後」の値を並べて出します。rustfmt が整形を諦めた箇所での違いは、自動的に意図した違いになります。未分類と直すべき違いは、似た形ごとにまとめて `tests/.cache/parity-diffs.txt` に多い順で書き出します。

**小さなケース**（`tests/parity/*.in.rs` と rustfmt 自身のテスト）は回帰検知用で、不一致でも失敗にはしません。`--update-baseline` で一致しているものを `baseline.txt` に記録すると、以後それが外れたときに「回帰」と表示します。

### rustfmt が諦めた箇所の見つけ方

rustfmt は、整形できない部分を何も言わずに入力のまま出力します。それを期待値にしないよう、入力の改行位置とコメントを変えずに空白だけを増やし、もう一度整形します。本当に整形していれば結果は同じなので、変わった行が諦めた箇所です。マクロの中、属性、`#[rustfmt::skip]` の範囲は、そのまま残すのが正しいので空白を増やしません。

### 部門どうしの整合

`tests/run.py oracle` が次を確かめます。

- `parity/*.out.rs` と `better/*/rustfmt.rs` が、基準 rustfmt のいまの出力と同じ
- better の期待値が、rustfmt と違い、構文として正しく、内容を保ち、幅を守り、`[witness]` に裏付けられている。幅を超えてよいのは `overflow = true` のケースだけ
- 同じ設定、同じトークン列の項目に対して、parity と better が違う期待値を持っていない（登録済みの違いを除く）
- 登録に理由と原則がある

最後の整合は「同じコード」だけを比べます。better の規則が別のコードで parity の差になることは防げず、それは差分の分類で扱います。

基準の rustfmt を上げるときは、`tests/lib/common.py` のバージョンと `tests/corpus.toml` を変え、`tests/run.py oracle` の失敗を見てから `--bless` で記録を更新します。

## コーパス

rustfmt 自身のテストと、ripgrep、serde、regex、tokio を使います（ベンチマークには rust-analyzer も）。`tests/corpus.toml` に固定したコミットを取得し、リポジトリには含めません。rustfmt のテストのうち、契約にない設定を使うものは対象外です。

## ベンチマーク

`bench/run.py` が arf と rustfmt を交互に動かし、経過時間の中央値と最小値、ピークメモリを出します。

| 種目 | 見るもの |
|---|---|
| `startup` | `fn main() { return; }` だけの 1 ファイル。起動コスト |
| `typical` | 約 500 行の実在ファイル。保存時の整形に相当 |
| `huge` | 約 10 万行の 1 ファイル。単純な処理量 |
| `many_check`、`many_write` | 多数のファイル。並列化と入出力 |
| `nested_*` | rustfmt でも整形できる深さの入れ子。指数的に遅くならないこと |
| `deep_*` | 500 段の入れ子。スタックがあふれないこと |
| `long_*` | 長い式。二乗の処理が混ざっていないこと |

速さは、出力の行数も合わせて比べてください。rustfmt は手に負えない入力を整形せずに返すことがあり、その場合は行数が極端に少なく、時間も短くなります。rustfmt は多数のファイルを 1 プロセス、1 スレッドで処理します。結果を残すときは `--save FILE` を使います。`bench/baseline-rustfmt.json` は rustfmt だけを測った記録で、測定時の負荷も含みます。ほかの作業と同時に測った値は比較に使わないでください。
