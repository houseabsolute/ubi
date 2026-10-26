#!/usr/bin/env perl

use strict;
use warnings;

use File::Basename qw( basename dirname );

# Hooks live in the git dir that all worktrees share, so one hook there covers every worktree. The
# link below is relative to that dir, so this always works from the main checkout, which also makes
# the paths right when it's run from a subdirectory or from a linked worktree, where .git is a file.
my ( $common_dir, $hooks_dir ) = map { chomp; $_ }
    `git rev-parse --path-format=absolute --git-common-dir --git-path hooks`;
die "Could not find this repo's git dir.\n" if $? || !defined $hooks_dir;

# With a separate git dir, a bare repo or a submodule, the git dir isn't inside the checkout, so the
# relative link wouldn't point at the checkout's hook.
die "The git dir at $common_dir is not the .git dir of a checkout, so install the hook by hand.\n"
    unless basename($common_dir) eq '.git';
die "core.hooksPath is set, so git looks for hooks in $hooks_dir. Install the hook there by hand.\n"
    unless $hooks_dir eq "$common_dir/hooks";

my $main_checkout = dirname($common_dir);
chdir $main_checkout or die "Could not chdir to $main_checkout: $!\n";

symlink_hook('pre-commit');

sub symlink_hook {
    my $hook = shift;

    my $dot  = ".git/hooks/$hook";
    my $file = "git/hooks/$hook.sh";
    my $link = "../../$file";

    die "There is no $file in the main checkout at $main_checkout.\n"
        unless -e $file;

    # `-e` is false for a dangling symlink, so this checks `-l` too. Otherwise `symlink` would fail
    # because the path is taken.
    if ( -l $dot || -e $dot ) {
        if ( -l $dot ) {
            return if readlink($dot) eq $link;
        }
        die "You already have a hook at $main_checkout/$dot. Remove it and rerun this, or call"
            . " $file from your hook.\n";
    }

    symlink $link, $dot
        or die "Could not create $main_checkout/$dot: $!\n";
}
