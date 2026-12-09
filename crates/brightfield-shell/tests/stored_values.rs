//! **⌃` shows the grid's stored values in place of its formatted ones, and
//! back.** The housing sample's `median_income` holds `0.9302`, which the grid
//! draws at two places as `0.93`; with stored values showing it draws `0.9302`.
//! It is a view: the key writes nothing, and the next press goes back.

#[path = "support/scenes.rs"]
mod scenes;

use brightfield_shell::data_grid;

/// Whether the last frame drew `text` anywhere.
fn drew(win: &scenes::Window, text: &str) -> bool {
    win.drawn.iter().any(|(_, t)| t == text)
}

/// How many times the last frame drew `text`.
fn times(win: &scenes::Window, text: &str) -> usize {
    win.drawn.iter().filter(|(_, t)| t == text).count()
}

/// The housing sample with its rows on the canvas.
fn grid() -> scenes::Window {
    let mut win = scenes::data_file();
    win.press("cmd-alt-g");
    win.settle();
    assert!(
        drew(&win, "0.93"),
        "the grid did not draw median_income's first value at two places"
    );
    win
}

#[test]
fn ctrl_backtick_shows_the_stored_values_and_shows_the_formatted_ones_again() {
    let mut win = grid();
    assert!(
        !drew(&win, "0.9302"),
        "the grid drew a stored value unasked"
    );
    // The band and the list may print a statistic that reads 0.93 too, so the
    // cell is told apart by the count falling.
    let formatted = times(&win, "0.93");

    win.press("ctrl-`");
    assert_eq!(win.answered, ["show-stored-values"]);
    assert!(data_grid::showing_stored(&win.ctx));
    win.settle();
    assert!(
        drew(&win, "0.9302"),
        "the grid did not draw the stored 0.9302: {}",
        win.said()
    );
    assert!(
        times(&win, "0.93") < formatted,
        "the grid still drew the formatted 0.93"
    );

    win.press("ctrl-`");
    assert_eq!(win.answered, ["show-stored-values"]);
    assert!(!data_grid::showing_stored(&win.ctx));
    win.settle();
    assert_eq!(
        times(&win, "0.93"),
        formatted,
        "the grid did not go back to 0.93"
    );
    assert!(!drew(&win, "0.9302"), "the grid kept the stored 0.9302");
}

/// The ribbon's Grid tab and the View menu reach the same verb, so a click
/// shows stored values as the key does.
#[test]
fn the_verb_from_the_palette_or_a_menu_shows_the_stored_values() {
    let mut win = grid();
    win.choose("show-stored-values");
    assert_eq!(win.applied, ["show-stored-values"]);
    assert!(data_grid::showing_stored(&win.ctx));
    win.settle();
    assert!(drew(&win, "0.9302"));
}
