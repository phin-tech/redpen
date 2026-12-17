# The settings drive's steps, printed for scripts/check: $1 is light or dark, $2 the repo.
a=$1; w=$2
echo "settings general; expect-accounts 1; settings accounts; adding-account; sheet-shot build/shots/m-add-account-$a.png; key cmd-r; expect-rows 11"
