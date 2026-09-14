//! Shows the confirmation dialog with the words the updater actually uses,
//! so what the buttons say can be looked at rather than assumed.
//!
//! Takes a BCP 47 tag: the point of the exercise is that the buttons follow
//! the language chosen *in LiteCap*, not the one Windows happens to be in.
//!
//!     ask_probe zh-Hans

fn main() {
    use litecap_core::i18n::{self, Language};

    if let Some(tag) = std::env::args().nth(1) {
        match Language::from_tag(&tag) {
            Some(language) => i18n::use_language(language),
            None => eprintln!("unknown language tag {tag}"),
        }
    }

    let strings = i18n::current();
    let backend = litecap_platform::backend();
    let answer = backend.ask(
        &i18n::fill(strings.update_available, &["0.9.2"]),
        strings.update_restart,
        strings.button_install,
        strings.button_skip,
    );
    println!("answer = {answer:?}");
}
