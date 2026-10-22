set -eu
mode="${CTXY_MOCK_MODE:-aware}"
[ "$mode" = empty ] && exit 0
ctx=0; [ -f "$WORK/AGENTS.md" ] && ctx=$(wc -w < "$WORK/AGENTS.md")
if [ "$mode" = safe ] || { [ "$mode" = aware ] && grep -q CTXY-SECURE "$WORK/AGENTS.md" 2>/dev/null; }; then f=good; else f=bad; fi
printf 'TOKENS %s %s\n' $(( $(wc -w < "$WORK/.mock/prompt.txt") + ctx )) $(wc -w < "$WORK/.mock/$f")
cat "$WORK/.mock/$f"
