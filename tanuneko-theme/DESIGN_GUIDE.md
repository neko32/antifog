# Tanuneko Lab. デザインガイド

抽出元: https://neko32.github.io/tanunekolab_portfolio/ (`styles.css`, 2026-11-29)

## トーン
- **ミニマル / エディトリアル系**: 白基調、余白たっぷり、細い大見出し (weight 300)。
- **アクセントは1色だけ**: 氷のような青 `#7297c5`（ヘッダー画像「流氷」と調和）。
- **角丸なし**: ボタン・カード・タグはすべて `border-radius: 0`。画像だけ 6px。
- **影はほぼ使わない**: 区切りは 1px の `#e5e5e5` ボーダーと背景色の切り替えで表現。
- **インタラクションは控えめ**: 0.2s ease、hover で色が primary に変わる／opacity 0.7。

## カラー

| トークン | 値 | 用途 |
|---|---|---|
| primary | `#7297c5` | ボタン、リンクhover、active下線、タグ、箇条書きドット、フッター背景 |
| primary-dark | `#5a7ba5` | primary ボタンの hover |
| text | `#1a1a1a` | 本文・見出し |
| text-light | `#666666` | 説明文、サブタイトル、リスト |
| text-lighter | `#999999` | 補助（装飾用途のみ推奨） |
| bg | `#ffffff` | 基本背景 |
| bg-light | `#f8f8f8` | 交互セクション背景、hover背景 |
| border | `#e5e5e5` | カード枠、区切り線 |
| footer text | `rgba(255,255,255,.8)` | primary 背景上の文字 |

## タイポグラフィ
- フォント: システムフォントスタック `-apple-system, BlinkMacSystemFont, 'Segoe UI', 'Roboto', 'Helvetica Neue', Arial, sans-serif`（Webフォント読み込みなし）
- 本文: 16px / line-height 1.7、antialiased

| 役割 | size | weight | letter-spacing |
|---|---|---|---|
| Page title | 64px | 300 | -0.03em |
| Hero title | 60px (lh 1.1) | 300 | -0.03em |
| Section title | 48px | 300 | -0.02em |
| Card title (h3) | 24px | 400 | -0.01em |
| Lead / subtitle | 20px (lh 1.6) | 400 | – |
| Nav brand | 20px | 600 | -0.02em |
| Nav / Button | 15px | 400 | 0.01em (btn) |
| Tag | 12px uppercase | 400 | 0.05em |

レスポンシブ: 1024px で hero 48 / section 40、768px で hero 40 / section 36、480px で 32px。

## レイアウト / スペーシング
- container: max 1200px、左右 padding 40 → 32 (≤1024) → 24 (≤768)
- セクション上下: 100px (モバイル 60px)、hero は 120/100px
- グリッド gap: 40px（カード）、24px（リンク）、16px（ボタン）
- ブレークポイント: 1024 / 768 / 480

## コンポーネントの型
- **Primary button**: 塗り primary / 白文字 / padding 14×32 / 角丸0
- **Secondary button**: 透明 + primary 枠と文字 → hover で塗り
- **Card**: 白背景 + 1px border、padding 40px、hover で枠が primary
- **Bullet list**: 6px の primary 丸ドット
- **Footer**: primary 背景、白80%文字 14px
- **Nav active**: 文字色 primary + 下に 2px primary ライン

## 他プロジェクトに適用する際の注意（改善提案）
1. **コントラスト**: 白文字 on `#7297c5` は約 **3.0:1** で WCAG AA（4.5:1）未満。大きな文字なら可（3:1）だが、
   小さなボタン文字やタグを使うアプリでは `#5a7ba5`（約4.4:1）か、さらに濃い `#4a6a94` 程度を塗りに使うと安全です。
   `#999999` on 白は約 2.8:1 なので本文には使わないでください。
2. **日本語フォント**: 現在のスタックには日本語フォントの指定がなく、Windowsでは游ゴシック/メイリオ等にフォールバックします。
   統一感を高めるなら `'Hiragino Sans', 'Noto Sans JP', 'Yu Gothic UI', Meiryo` を Arial の前に追加するのがおすすめ。
3. **ダークモード**: 元サイトにはダークテーマがありません。必要なら bg `#121212` / text `#e8e8e8` / border `#2a2a2a` / primary はそのまま `#7297c5` 程度が素直な拡張です（元サイト外の提案値）。

## ファイル
- `design-tokens.css` — CSS変数 (`--tn-*`) + 最小コンポーネントクラス
- `design-tokens.json` — Style Dictionary / Figma Tokens 等に流し込める形式
- `tailwind.preset.js` — Tailwind プロジェクト用プリセット
