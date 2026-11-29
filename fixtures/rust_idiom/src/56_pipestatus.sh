# `${PIPESTATUS[…]}` observes EVERY stage's status, so no stage's status write
# may be dropped: `false | true` must leave 1 and 0. An in-process stage used
# to lose its `store(0)` to the unread-status liveness and report the chain's
# status instead (`ps=1-1` where bash says `ps=1-0`).
false | true
echo "ps=${PIPESTATUS[0]}-${PIPESTATUS[1]}"
printf 'a\nb\n' | wc -l
echo "ps2=${PIPESTATUS[0]}-${PIPESTATUS[1]}"
