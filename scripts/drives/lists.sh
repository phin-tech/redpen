# The lists drive's steps, printed for scripts/check: $1 is light or dark, $2 the repo.
a=$1; w=$2
echo "lists-type org:phin-tech\\s; lists-save Phin; lists-expect-count Phin 3; place everything; wait; expect-rows 11; lists-search Phin; wait; select first; lists-snooze +2d; expect-rows 2; undo; expect-rows 3; lists-clear; select first; lists-exclude week; expect-rows 10; undo; expect-rows 11; select first; lists-only; expect-rows 1; undo; expect-rows 11; shot build/shots/m-lists-$a.png"
