use dictation_types::{ChineseScript, Languages};
use text::write_chinese;

fn langs(spec: &str) -> Languages {
    Languages::parse(spec).unwrap()
}

#[test]
fn traditional_turns_simplified() {
    assert_eq!(
        write_chinese(
            "女子坐式團體中有四位滑雪者",
            ChineseScript::Simplified,
            &langs("zh")
        ),
        "女子坐式团体中有四位滑雪者"
    );
}

#[test]
fn simplified_takes_the_chosen_regions_forms() {
    let said = "女子坐膝团体中有四位滑雪者未能完成比赛";
    assert_eq!(
        write_chinese(said, ChineseScript::TraditionalHongKong, &langs("yue")),
        "女子坐膝團體中有四位滑雪者未能完成比賽"
    );
    assert_eq!(
        write_chinese("群岛", ChineseScript::TraditionalHongKong, &langs("yue")),
        "羣島"
    );
    assert_eq!(
        write_chinese("群岛", ChineseScript::TraditionalTaiwan, &langs("zh")),
        "群島"
    );
}

#[test]
fn words_of_other_scripts_stay_as_they_are() {
    assert_eq!(
        write_chinese(
            "所以我come from福建。",
            ChineseScript::TraditionalTaiwan,
            &langs("zh+en")
        ),
        "所以我come from福建。"
    );
}

#[test]
fn japanese_is_left_alone() {
    assert_eq!(
        write_chinese(
            "学校に行きます",
            ChineseScript::TraditionalTaiwan,
            &langs("zh+ja")
        ),
        "学校に行きます"
    );
}

#[test]
fn nothing_changes_without_a_language_written_in_chinese() {
    assert_eq!(
        write_chinese("团体", ChineseScript::TraditionalTaiwan, &langs("ja")),
        "团体"
    );
}

#[test]
fn only_characters_change_never_words() {
    assert_eq!(
        write_chinese("軟體很好", ChineseScript::Simplified, &langs("zh")),
        "软体很好"
    );
    assert_eq!(
        write_chinese("软件很好", ChineseScript::TraditionalTaiwan, &langs("zh")),
        "軟件很好"
    );
}
