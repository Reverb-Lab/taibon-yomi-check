#!/usr/bin/env bash
# scripts/cleanup_private.sh — _private/ 配下に一時配置した実台本・実録音だけを安全に削除する掃除スクリプト
# 既定は dry-run（削除せず一覧表示のみ）。--execute を付けたときだけ削除を実行し、.gitkeep と _private/ 外は絶対保護する

set -euo pipefail

# スクリプト自身の場所からリポジトリルートと _private ディレクトリの絶対パスを確定する。
# cd + pwd -P を使うことで、シンボリックリンク（別の場所へのショートカット）経由の誤爆を防ぐ。
SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd -P)"
REPO_ROOT="$(cd "${SCRIPT_DIR}/.." && pwd -P)"
PRIVATE_DIR="${REPO_ROOT}/_private"
EXECUTE_MODE="false"

# 使い方メッセージを表示する関数。
# 引数: なし → 戻り値: 0（標準出力へヘルプを表示）
print_usage() {
  cat <<'EOF'
使い方:
  bash scripts/cleanup_private.sh            # dry-run（削除予定ファイルを表示するだけで消さない）
  bash scripts/cleanup_private.sh --execute  # _private/ 配下の実台本・実録音を削除（.gitkeep は保護）
  bash scripts/cleanup_private.sh --help     # このヘルプを表示
EOF
}

# コマンドライン引数を厳格に解析し、想定外のオプションが渡されたら即エラー終了する。
# 知らないスイッチを無視して誤削除する事故を防ぐための検問所。
while [[ $# -gt 0 ]]; do
  case "$1" in
    --execute)
      EXECUTE_MODE="true"
      shift
      ;;
    --dry-run)
      EXECUTE_MODE="false"
      shift
      ;;
    -h|--help)
      print_usage
      exit 0
      ;;
    *)
      echo "[ERROR] 未対応のオプションです: $1" >&2
      print_usage >&2
      exit 2
      ;;
  esac
done

# 削除先が本当にリポジトリ直下の実体ディレクトリ "_private" であるかを多重チェックする。
# 家の掃除で言えば「ゴミ箱以外の引き出しには絶対に手を伸ばさない」ための安全ロック。
validate_private_dir() {
  if [[ -z "${REPO_ROOT}" || "${REPO_ROOT}" == "/" ]]; then
    echo "[ERROR] リポジトリルートが不正なため中止しました: '${REPO_ROOT}'" >&2
    exit 1
  fi
  if [[ -L "${PRIVATE_DIR}" ]]; then
    echo "[ERROR] _private がシンボリックリンクのため安全のため中止しました: ${PRIVATE_DIR}" >&2
    exit 1
  fi
  if [[ ! -d "${PRIVATE_DIR}" ]]; then
    echo "[INFO] _private ディレクトリが存在しません（掃除対象なし）: ${PRIVATE_DIR}"
    exit 0
  fi
  local resolved_private
  resolved_private="$(cd "${PRIVATE_DIR}" && pwd -P)"
  if [[ "${resolved_private}" != "${REPO_ROOT}/_private" ]]; then
    echo "[ERROR] _private の実体パスが想定外のため中止しました: ${resolved_private}" >&2
    exit 1
  fi
}

# _private/ の直下にある .gitkeep 以外の全エントリ（実台本PDF・実録音フォルダ等）を列挙して処理する。
# 引数: なし → 戻り値: 0（dry-run または安全削除の完了）
run_cleanup() {
  local targets=()
  local entry=""

  # find -mindepth 1 -maxdepth 1 を使い、_private/ の直下項目だけを NUL 区切りで安全に回収する。
  # スペースや日本語を含むファイル名でも壊れずに1件ずつ配列へ格納できる。
  while IFS= read -r -d '' entry; do
    if [[ "$(basename "${entry}")" == ".gitkeep" ]]; then
      continue
    fi
    targets+=("${entry}")
  done < <(find "${PRIVATE_DIR}" -mindepth 1 -maxdepth 1 -print0 | sort -z)

  # 削除対象が 0 件なら何もせず安全に終了する。
  if [[ ${#targets[@]} -eq 0 ]]; then
    echo "[OK] _private/ はすでにクリーンです（.gitkeep のみ、削除対象 0 件）。"
    return 0
  fi

  # 既定の dry-run モードでは一覧だけ表示し、--execute 指定時のみ削除を実行する。
  if [[ "${EXECUTE_MODE}" != "true" ]]; then
    echo "[DRY-RUN] 以下の ${#targets[@]} 件が削除対象です（まだ削除していません）:"
    for entry in "${targets[@]}"; do
      echo "  - ${entry}"
    done
    echo "[DRY-RUN] 実際に削除するには --execute を付けて再実行してください。"
    return 0
  fi

  # 本削除モード: 各パスが必ず "${PRIVATE_DIR}/" で始まることを再確認してから 1 件ずつ削除する。
  echo "[EXECUTE] _private/ 配下の ${#targets[@]} 件を削除します（.gitkeep は保護）:"
  for entry in "${targets[@]}"; do
    if [[ "${entry}" != "${PRIVATE_DIR}/"* ]]; then
      echo "[ERROR] _private 外のパスを検知したため即中止しました: ${entry}" >&2
      exit 1
    fi
    rm -rf -- "${entry}"
    echo "  [DELETED] ${entry}"
  done

  # .gitkeep が万一無ければ空ファイルとして復元し、Git のディレクトリ構成を維持する。
  if [[ ! -f "${PRIVATE_DIR}/.gitkeep" ]]; then
    : > "${PRIVATE_DIR}/.gitkeep"
  fi
  echo "[OK] _private/ の掃除が完了しました（.gitkeep 保持済）。"
}

validate_private_dir
run_cleanup
