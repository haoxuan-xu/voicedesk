use text::{LearningDiffConfig, LearningPair, extract_learning_pairs, grapheme_similarity};

fn default_config() -> LearningDiffConfig {
    LearningDiffConfig {
        min_candidate_graphemes: 2,
        max_candidate_graphemes: 32,
        max_edits_per_utterance: 3,
        min_similarity: 0.4,
    }
}

fn pair(misheard: &str, canonical: &str) -> LearningPair {
    LearningPair {
        misheard: misheard.to_owned(),
        canonical: canonical.to_owned(),
    }
}

#[test]
fn extracts_english_spelling_casing_and_multiword_corrections() {
    let cfg = default_config();

    assert_eq!(
        extract_learning_pairs(
            "we deploy services on kubernetis every week",
            "We deploy services on Kubernetes every week.",
            &cfg,
        ),
        vec![pair("kubernetis", "Kubernetes")]
    );

    assert_eq!(
        extract_learning_pairs(
            "I use chat gpt and tensor flow daily",
            "I use ChatGPT and TensorFlow daily",
            &cfg,
        ),
        vec![
            pair("chat gpt", "ChatGPT"),
            pair("tensor flow", "TensorFlow"),
        ]
    );
    assert_eq!(
        extract_learning_pairs(
            "we build apps with react native here",
            "we build apps with React Native here",
            &cfg,
        ),
        vec![pair("react native", "React Native")]
    );

    assert!(
        extract_learning_pairs(
            "hello world. today is fine",
            "Hello world. Today is fine.",
            &cfg
        )
        .is_empty()
    );
    assert_eq!(
        extract_learning_pairs("iphone works well", "iPhone works well", &cfg),
        vec![pair("iphone", "iPhone")]
    );
    assert_eq!(
        extract_learning_pairs("api returned fast", "API returned fast", &cfg),
        vec![pair("api", "API")]
    );
}

#[test]
fn extracts_chinese_corrections_without_whitespace_splitting() {
    let cfg = default_config();

    assert_eq!(
        extract_learning_pairs(
            "我们每天都用酷波部署后端服务",
            "我们每天都用库伯部署后端服务。",
            &cfg,
        ),
        vec![pair("酷波", "库伯")]
    );

    assert_eq!(
        extract_learning_pairs("先打开赛搜，再开始录音", "先打开声说。再开始录音", &cfg),
        vec![pair("赛搜", "声说")]
    );

    assert_eq!(
        extract_learning_pairs("今天去平果店买电脑", "今天去苹果店买电脑", &cfg),
        vec![pair("平果", "苹果")]
    );
    assert_eq!(
        extract_learning_pairs("今天找张卫。", "今天找张伟。", &cfg),
        vec![pair("张卫", "张伟")]
    );
    assert_eq!(
        extract_learning_pairs("嗯，平果店开了", "嗯，苹果店开了", &cfg),
        vec![pair("平果", "苹果")]
    );
    assert_eq!(
        extract_learning_pairs("今天和章小卫开会", "今天和张小伟开会", &cfg),
        vec![pair("章小卫", "张小伟")]
    );
    assert_eq!(
        extract_learning_pairs("我们用库博特", "我们用库伯", &cfg),
        vec![pair("库博特", "库伯")]
    );

    assert!(extract_learning_pairs("平", "苹", &cfg).is_empty());
    assert!(extract_learning_pairs("嗯，平，好", "嗯，苹，好", &cfg).is_empty());
}

#[test]
fn expands_unspaced_single_grapheme_edits_within_script_and_punctuation_boundaries() {
    let cfg = default_config();

    assert_eq!(
        extract_learning_pairs("今日は人工知能の会議", "今日は人工知脳の会議", &cfg),
        vec![pair("知能", "知脳")]
    );
    assert_eq!(
        extract_learning_pairs("私は平果を食べます", "私は苹果を食べます", &cfg),
        vec![pair("平果", "苹果")]
    );

    assert_eq!(
        extract_learning_pairs("ไปซื้อผลไม้", "ไปซื้อพลไม้", &cfg),
        vec![pair("ผล", "พล")]
    );

    assert_eq!(
        extract_learning_pairs("我买平果手鸡", "我买苹果手机", &cfg),
        vec![pair("平果", "苹果"), pair("手鸡", "手机")]
    );

    let wider = LearningDiffConfig {
        min_candidate_graphemes: 3,
        ..cfg
    };
    assert_eq!(
        extract_learning_pairs("今天去平果店买电脑", "今天去苹果店买电脑", &wider),
        vec![pair("去平果", "去苹果")]
    );

    assert!(extract_learning_pairs("I saw a dog", "I saw an dog", &cfg).is_empty());
}

#[test]
fn extracts_japanese_katakana_and_kanji_corrections() {
    let cfg = default_config();

    assert_eq!(
        extract_learning_pairs(
            "新しいテストを実行します",
            "新しいテキストを実行します。",
            &cfg,
        ),
        vec![pair("テスト", "テキスト")]
    );

    assert_eq!(
        extract_learning_pairs(
            "今日は人工知能の会議があります",
            "今日は人工頭脳の会議があります。",
            &cfg,
        ),
        vec![pair("知能", "頭脳")]
    );
}

#[test]
fn extracts_mixed_script_transliteration_corrections() {
    let cfg = default_config();

    assert_eq!(
        extract_learning_pairs(
            "请打开赛搜开始今天的语音记录",
            "请打开 VoiceDeck 开始今天的语音记录",
            &cfg
        ),
        vec![pair("赛搜", "VoiceDeck")]
    );

    assert_eq!(
        extract_learning_pairs(
            "请打开赛搜开始今天的语音记录",
            "请打开VoiceDeck开始今天的语音记录",
            &cfg
        ),
        vec![pair("赛搜", "VoiceDeck")]
    );

    assert_eq!(
        extract_learning_pairs(
            "毎日サイソーで音声入力をしています",
            "毎日VoiceDeckで音声入力をしています",
            &cfg,
        ),
        vec![pair("サイソー", "VoiceDeck")]
    );
}

#[test]
fn discards_utterances_with_too_many_edits_as_rewrites() {
    let cfg = default_config();

    let pairs = extract_learning_pairs(
        "we use alpha one and beta two and gamma three and delta four every day",
        "we use ALPHA one and BETA two and GAMMA three and DELTA four every day",
        &cfg,
    );
    assert!(pairs.is_empty());

    let kept = extract_learning_pairs(
        "we use alpha one and beta two and gamma three every day",
        "we use ALPHA one and BETA two and GAMMA three every day",
        &cfg,
    );
    assert_eq!(
        kept,
        vec![
            pair("alpha", "ALPHA"),
            pair("beta", "BETA"),
            pair("gamma", "GAMMA"),
        ]
    );
}

#[test]
fn filters_low_similarity_rewrites() {
    let cfg = default_config();

    let sim = grapheme_similarity("今天天气很好我们去散步", "明天上午九点开项目评审会");
    assert!(
        sim < cfg.min_similarity,
        "expected low similarity, got {sim}"
    );
    assert!(
        extract_learning_pairs("今天天气很好我们去散步", "明天上午九点开项目评审会", &cfg)
            .is_empty()
    );

    assert!(extract_learning_pairs("hello world", "goodbye everyone", &cfg).is_empty());
    assert!(extract_learning_pairs("apple", "banana", &cfg).is_empty());

    let strict = LearningDiffConfig {
        min_similarity: 0.9,
        ..cfg
    };
    assert!(extract_learning_pairs("请打开赛搜录音", "请打开VoiceDeck录音", &strict).is_empty());
}

#[test]
fn respects_grapheme_cluster_length_bounds_and_deduplicates_pairs() {
    let short_cap = LearningDiffConfig {
        min_candidate_graphemes: 2,
        max_candidate_graphemes: 4,
        max_edits_per_utterance: 3,
        min_similarity: 0.4,
    };

    assert_eq!(
        extract_learning_pairs(
            "meet at the cafe today",
            "meet at the cafe\u{0301} today",
            &short_cap
        ),
        vec![pair("cafe", "cafe\u{0301}")]
    );

    assert!(
        extract_learning_pairs("use kubernetis today", "use Kubernetes today", &short_cap)
            .is_empty()
    );

    let cfg = default_config();
    assert_eq!(
        extract_learning_pairs(
            "我们在用赛搜做笔记，赛搜真的很好用",
            "我们在用VoiceDeck做笔记，VoiceDeck真的很好用",
            &cfg,
        ),
        vec![pair("赛搜", "VoiceDeck")]
    );

    assert!(extract_learning_pairs("hello world", "hello world", &cfg).is_empty());
    assert!(extract_learning_pairs("hello world", "hello brave world", &cfg).is_empty());
    assert!(extract_learning_pairs("hello brave world", "hello world", &cfg).is_empty());
}
