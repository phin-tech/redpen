# The actions drive's steps, printed for scripts/check: $1 is light or dark, $2 the repo.
a=$1; w=$2
steps="select first; wait 1"
for ask in comment approve request-changes close reviewers add-labels remove-labels; do
  case $ask in
    comment) fill="Looks good, but see the note on queue.rs.";;
    approve) fill="Thanks, this reads well.";;
    request-changes) fill="Please add a test for the empty case.";;
    close) fill="Superseded by #3.";;
    reviewers) fill="@ana, bo phin-tech/core";;
    *) fill="needs review, good first issue";;
  esac
  steps="$steps; forge $ask; expect-sheet shown; expect-forge-asking $ask; forge-fill $fill; forge-shot build/shots/forge-$ask-$a.png; forge-send; expect-forge-said A driven run never acts on a Forge; expect-sheet shown; forge-cancel; expect-sheet none; expect-forge-asking none"
done
for merge in squash merge rebase when-ready; do
  steps="$steps; forge $merge; expect-forge-asking $merge; forge-shot build/shots/forge-$merge-$a.png; forge-confirm; expect-forge-asking none; expect-forge-said never acts on a Forge; forge-dismiss"
done
for act in reopen update-branch ready draft; do
  steps="$steps; forge $act; expect-forge-said never acts on a Forge; forge-dismiss"
done
steps="$steps; expect-forge-done none; show checks; wait 1; expect-checks-error never asks the Forge; checks-fixture $w/ffi/fixtures/checks.json; wait 1; expect-checks 4; checks-read-log; expect-checks-error never asks the Forge; checks-log-fixture $w/ffi/fixtures/checks-log.txt; checks-read-log; expect-checks-log mismatched types; shot build/shots/checks-log-$a.png; checks-select 2; shot build/shots/checks-pending-$a.png; checks-select 4; shot build/shots/checks-none-$a.png"
echo "$steps"
