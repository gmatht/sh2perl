#!/usr/bin/env perl
use strict;
use warnings;
$0 = 'tests/tier1/braced_only_export.sh';
our $CHILD_ERROR = 0;

use feature 'say';

sub __sh_str {
    my $__v = shift();
    return defined($__v) ? $__v : q{};
}

our @__sh_args;
our $__sh_args_n;
@__sh_args = @ARGV;
$__sh_args_n = scalar(@__sh_args);
my $v;
my $w;
my $nope = '';

$v = "set";
$? = ((length('(((defined($v) && length($v)) ? $v : "set"))')) ? 0 : 1) << 8; $CHILD_ERROR = $? >> 8;
if ($? == 0) {
    print "eval-joined\n";
    $? = 0 << 8; $CHILD_ERROR = $? >> 8;
    $? = 0 << 8; $CHILD_ERROR = $? >> 8;
} else {
$CHILD_ERROR = $? >> 8;
}
$w = $__sh_args[0];
$ENV{w} = $w;
system('bash', '-c', q('eval' 'test' '${w+set}' && 'echo' 'eval-exported' || 'echo' 'eval-not-exported'));$CHILD_ERROR = $? >> 8;
system('bash', '-c', q('eval' 'test' '${nope+set}' && 'echo' 'nope-plus-set' || 'echo' 'nope-unset'));$CHILD_ERROR = $? >> 8;
system('bash', '-c', q('eval' 'test' '${nope-or-default}' && 'echo' 'nope-default-fired' || 'echo' 'nope-default-missing'));$CHILD_ERROR = $? >> 8;
$v = "";
$ENV{v} = $v;
system('bash', '-c', q('eval' 'test' '${v-or-default}' && 'echo' 'v-empty-set' || 'echo' 'v-empty-unset'));$CHILD_ERROR = $? >> 8;
$ENV{v} = $v;
system('bash', '-c', q('printf' '%s\\n' 'ok' | 'sed' "s/ok/${v+set}/"));
say "value=" . __sh_str(((defined($v) ? "set" : '')));
$? = 0 << 8; $CHILD_ERROR = $? >> 8;

exit $? >> 8;
