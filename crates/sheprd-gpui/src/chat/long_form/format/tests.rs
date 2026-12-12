use super::*;

fn run(mark: Mark, text: &str, selected: Range<usize>) -> (String, String) {
    let (out, range) = apply(mark, text, selected);
    let picked = out[range].to_owned();
    (out, picked)
}

#[test]
fn bold_wraps_the_selection_and_a_second_press_unwraps_it() {
    let (out, picked) = run(Mark::Bold, "make it loud", 8..12);
    assert_eq!(out, "make it **loud**");
    assert_eq!(picked, "loud");
    let (range_start, range_end) = (10, 14);
    let (back, picked) = run(Mark::Bold, &out, range_start..range_end);
    assert_eq!(back, "make it loud");
    assert_eq!(picked, "loud");
}

#[test]
fn a_mark_selected_with_its_words_comes_off() {
    let (out, picked) = run(Mark::Code, "run `just ci` now", 4..13);
    assert_eq!(out, "run just ci now");
    assert_eq!(picked, "just ci");
}

#[test]
fn an_empty_selection_leaves_the_caret_between_the_marks() {
    let (out, range) = apply(Mark::Italic, "ab", 1..1);
    assert_eq!(out, "a__b");
    assert_eq!(range, 2..2);
}

#[test]
fn a_link_puts_the_caret_where_the_address_goes() {
    let (out, range) = apply(Mark::Link, "see docs here", 4..8);
    assert_eq!(out, "see [docs]() here");
    assert_eq!(range, 11..11);
    let (out, range) = apply(Mark::Link, "", 0..0);
    assert_eq!(out, "[]()");
    assert_eq!(range, 1..1);
}

#[test]
fn bullets_mark_every_selected_line_and_toggle_off() {
    let text = "intro\none\ntwo\nend";
    let (out, picked) = run(Mark::Bullet, text, 7..11);
    assert_eq!(out, "intro\n- one\n- two\nend");
    assert_eq!(picked, "- one\n- two");
    let (back, _) = run(Mark::Bullet, &out, 6..17);
    assert_eq!(back, text);
}

#[test]
fn numbers_count_up_and_skip_blank_lines() {
    let (out, _) = run(Mark::Numbered, "a\n\nb\nc", 0..6);
    assert_eq!(out, "1. a\n\n2. b\n3. c");
    let (back, _) = run(Mark::Numbered, &out, 0..out.len());
    assert_eq!(back, "a\n\nb\nc");
}

#[test]
fn a_heading_keeps_the_caret_in_its_words() {
    let (out, range) = apply(Mark::Heading, "title\nbody", 2..2);
    assert_eq!(out, "## title\nbody");
    assert_eq!(range, 5..5);
}

#[test]
fn a_selection_ending_at_a_line_start_leaves_that_line_alone() {
    let (out, _) = run(Mark::Bullet, "one\ntwo", 0..4);
    assert_eq!(out, "- one\ntwo");
}

#[test]
fn a_code_block_fences_the_lines_and_selects_them() {
    let (out, picked) = run(Mark::CodeBlock, "say\nls -la\nok", 5..6);
    assert_eq!(out, "say\n```\nls -la\n```\nok");
    assert_eq!(picked, "ls -la");
    let (out, range) = apply(Mark::CodeBlock, "", 0..0);
    assert_eq!(out, "```\n\n```");
    assert_eq!(range, 4..4);
}

#[test]
fn offsets_inside_a_character_snap_to_its_start() {
    let (out, range) = apply(Mark::Bold, "é", 1..2);
    assert_eq!(out, "**é**");
    assert_eq!(range, 2..4);
}

#[test]
fn a_second_code_block_press_takes_the_fences_off() {
    let text = "say\nls -la\nok";
    let (out, range) = apply(Mark::CodeBlock, text, 5..6);
    let (back, picked) = run(Mark::CodeBlock, &out, range);
    assert_eq!(back, text);
    assert_eq!(picked, "ls -la");
    // Selected with its fences too.
    let (back, picked) = run(Mark::CodeBlock, "```\nls\n```", 0..10);
    assert_eq!(back, "ls");
    assert_eq!(picked, "ls");
    // An empty block opened by mistake goes away.
    let (out, range) = apply(Mark::CodeBlock, "", 0..0);
    assert_eq!(apply(Mark::CodeBlock, &out, range).0, "");
}

#[test]
fn a_second_link_press_leaves_the_words_alone() {
    let (out, range) = apply(Mark::Link, "see docs here", 4..8);
    let (back, range) = apply(Mark::Link, &out, range);
    assert_eq!(back, "see docs here");
    assert_eq!(range, 8..8);
    let (back, picked) = run(Mark::Link, "see [docs](https://a.b) here", 5..9);
    assert_eq!(back, "see docs here");
    assert_eq!(picked, "docs");
    let (out, range) = apply(Mark::Link, "", 0..0);
    assert_eq!(apply(Mark::Link, &out, range).0, "");
}
