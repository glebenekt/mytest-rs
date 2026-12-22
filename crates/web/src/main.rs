mod icons;

use icons::{Icon, IconName};
use leptos::prelude::*;
use mytest_core::{OptionItem, Question, TestResult};
use wasm_bindgen::JsCast;
use wasm_bindgen_futures::{spawn_local, JsFuture};
use web_sys::HtmlInputElement;

fn main() {
    console_error_panic_hook::set_once();
    leptos::mount::mount_to_body(App);
}

async fn parse_file(file: web_sys::File) -> Result<TestResult, String> {
    let value = JsFuture::from(file.array_buffer())
        .await
        .map_err(|_| "не удалось прочитать файл".to_string())?;
    let array = js_sys::Uint8Array::new(&value);
    let mut buf = vec![0u8; array.length() as usize];
    array.copy_to(&mut buf);
    mytest_core::parse_mtf(&buf).map_err(|e| e.to_string())
}

fn handle_file(
    file: web_sys::File,
    set_data: WriteSignal<Option<Result<TestResult, String>>>,
    set_filename: WriteSignal<String>,
) {
    set_filename.set(file.name());
    spawn_local(async move {
        let res = parse_file(file).await;
        set_data.set(Some(res));
    });
}

fn download_json(result: &TestResult) {
    let Ok(json) = serde_json::to_string_pretty(result) else {
        return;
    };
    let parts = js_sys::Array::new();
    parts.push(&wasm_bindgen::JsValue::from_str(&json));
    let opts = web_sys::BlobPropertyBag::new();
    opts.set_type("application/json");
    let Ok(blob) = web_sys::Blob::new_with_str_sequence_and_options(&parts, &opts) else {
        return;
    };
    let Ok(url) = web_sys::Url::create_object_url_with_blob(&blob) else {
        return;
    };
    let Some(window) = web_sys::window() else {
        return;
    };
    let Some(document) = window.document() else {
        return;
    };
    let Ok(el) = document.create_element("a") else {
        return;
    };
    let a: web_sys::HtmlAnchorElement = el.unchecked_into();
    a.set_href(&url);
    a.set_download("result.json");
    a.click();
    let _ = web_sys::Url::revoke_object_url(&url);
}

fn type_label(kind: &str) -> &'static str {
    match kind {
        "single_choice" => "Один ответ",
        "multiple_choice" => "Несколько ответов",
        "ordering" => "Порядок",
        "matching" => "Соответствие",
        "true_false" => "Да / Нет",
        "numeric_input" => "Число",
        "text_input" => "Текст",
        "hotspot" => "Область",
        "word_scramble" => "Перестановка букв",
        _ => "Неизвестный тип",
    }
}

const TYPE_FILTERS: [(&str, &str); 10] = [
    ("all", "Все типы"),
    ("single_choice", "Один ответ"),
    ("multiple_choice", "Несколько ответов"),
    ("ordering", "Порядок"),
    ("matching", "Соответствие"),
    ("true_false", "Да / Нет"),
    ("numeric_input", "Число"),
    ("text_input", "Текст"),
    ("hotspot", "Область"),
    ("word_scramble", "Перестановка букв"),
];

fn question_matches(q: &Question, query: &str) -> bool {
    if query.is_empty() {
        return true;
    }
    if q.question.to_lowercase().contains(query) {
        return true;
    }
    if let Some(opts) = &q.options
        && opts.iter().any(|o| o.text.to_lowercase().contains(query))
    {
        return true;
    }
    if let Some(pairs) = &q.pairs
        && pairs.iter().any(|p| {
            p.left.to_lowercase().contains(query)
                || p.right
                    .as_deref()
                    .map(|r| r.to_lowercase().contains(query))
                    .unwrap_or(false)
        })
    {
        return true;
    }
    if let Some(ans) = &q.text_answer
        && ans.to_lowercase().contains(query)
    {
        return true;
    }
    false
}

#[component]
fn App() -> impl IntoView {
    let (data, set_data) = signal::<Option<Result<TestResult, String>>>(None);
    let (filename, set_filename) = signal(String::new());
    let (dragging, set_dragging) = signal(false);
    let (show_answers, set_show_answers) = signal(true);
    let (query, set_query) = signal(String::new());
    let (type_filter, set_type_filter) = signal("all".to_string());

    let on_pick = move |ev: web_sys::Event| {
        if let Some(target) = ev.target() {
            let input: HtmlInputElement = target.unchecked_into();
            if let Some(files) = input.files()
                && let Some(file) = files.get(0)
            {
                handle_file(file, set_data, set_filename);
            }
        }
    };

    let on_drop = move |ev: web_sys::DragEvent| {
        ev.prevent_default();
        set_dragging.set(false);
        if let Some(dt) = ev.data_transfer()
            && let Some(files) = dt.files()
            && let Some(file) = files.get(0)
        {
            handle_file(file, set_data, set_filename);
        }
    };

    let filtered = Memo::new(move |_| {
        let Some(Ok(result)) = data.get() else {
            return Vec::new();
        };
        let q = query.get().trim().to_lowercase();
        let tf = type_filter.get();
        result
            .questions
            .into_iter()
            .filter(|item| {
                (tf == "all" || item.kind == tf) && question_matches(item, &q)
            })
            .collect::<Vec<_>>()
    });

    view! {
        <div class="page">
            <header class="hero">
                <h1>"MyTest Answers"</h1>
                <p class="sub">
                    "Кинь сюда файл "
                    <code>".mtf"</code>
                    " — покажем вопросы и правильные ответы. Файл никуда не отправляется: всё разбирается прямо в браузере."
                </p>
            </header>

            <section
                class="dropzone"
                class:active=move || dragging.get()
                on:dragover=move |ev: web_sys::DragEvent| {
                    ev.prevent_default();
                    set_dragging.set(true);
                }
                on:dragleave=move |_| set_dragging.set(false)
                on:drop=on_drop
            >
                <div class="drop-icon">
                    <Icon name=IconName::CloudUpload />
                </div>
                <p>"Перетащи файл теста сюда или"</p>
                <label class="pick">
                    "выбери файл"
                    <input type="file" accept=".mtf" on:change=on_pick />
                </label>
                {move || {
                    (!filename.get().is_empty())
                        .then(|| view! { <span class="fname">{move || filename.get()}</span> })
                }}
            </section>

            {move || match data.get() {
                None => ().into_any(),
                Some(Err(e)) => {
                    view! {
                        <div class="error">
                            <Icon name=IconName::Error />
                            <span>"Не удалось разобрать файл: " {e}</span>
                        </div>
                    }
                    .into_any()
                }
                Some(Ok(result)) => {
                    let version = result.version.clone();
                    let total = result.questions.len();
                    let result_for_dl = result.clone();
                    let result_for_types = result.clone();
                    let type_options = TYPE_FILTERS
                        .iter()
                        .map(|(val, label)| {
                            let present = *val == "all"
                                || result_for_types
                                    .questions
                                    .iter()
                                    .any(|q| q.kind == *val);
                            view! {
                                <option value=*val disabled=!present>
                                    {*label}
                                </option>
                            }
                        })
                        .collect_view();

                    view! {
                        <div class="result">
                            <div class="meta">
                                <span class="chip">"Формат: MyTestX"</span>
                                <span class="chip">"Версия: " {version}</span>
                                <span class="chip">"Вопросов: " {total}</span>
                            </div>

                            <div class="toolbar">
                                <div class="search-wrap">
                                    <Icon name=IconName::Search />
                                    <input
                                        type="search"
                                        placeholder="Поиск по вопросам и ответам…"
                                        prop:value=move || query.get()
                                        on:input=move |ev| set_query.set(event_target_value(&ev))
                                    />
                                </div>
                                <select
                                    prop:value=move || type_filter.get()
                                    on:change=move |ev| set_type_filter.set(event_target_value(&ev))
                                >
                                    {type_options}
                                </select>
                                <button
                                    class="toggle"
                                    class:on=move || show_answers.get()
                                    aria-pressed=move || show_answers.get().to_string()
                                    on:click=move |_| set_show_answers.update(|v| *v = !*v)
                                >
                                    {move || {
                                        if show_answers.get() {
                                            view! { <Icon name=IconName::Visibility /> }.into_any()
                                        } else {
                                            view! { <Icon name=IconName::VisibilityOff /> }.into_any()
                                        }
                                    }}
                                    "Показывать ответы"
                                </button>
                                <button on:click=move |_| download_json(&result_for_dl)>
                                    <Icon name=IconName::Download />
                                    "Скачать JSON"
                                </button>
                            </div>

                            <div class="list">
                                {move || {
                                    let items = filtered.get();
                                    if items.is_empty() {
                                        view! {
                                            <p class="muted">
                                                <Icon name=IconName::SearchOff />
                                                "Ничего не найдено"
                                            </p>
                                        }
                                        .into_any()
                                    } else {
                                        let show = show_answers.get();
                                        view! {
                                            {items
                                                .into_iter()
                                                .map(|q| {
                                                    view! {
                                                        <QuestionCard question=q show_answers=show />
                                                    }
                                                })
                                                .collect_view()}
                                        }
                                        .into_any()
                                    }
                                }}
                            </div>
                        </div>
                    }
                    .into_any()
                }
            }}
        </div>
    }
}

fn option_list(options: &[OptionItem]) -> Vec<OptionItem> {
    options.to_vec()
}

#[component]
fn QuestionCard(question: Question, show_answers: bool) -> impl IntoView {
    let number = question.number;
    let kind = question.kind.clone();
    let type_id = question.type_id;
    let points = question.points;
    let has_picture = question.has_picture;
    let q_text = question.question.clone();
    let hint = question.hint.clone().filter(|h| !h.is_empty());
    let text_answer = question.text_answer.clone();
    let text_answers = question.text_answers.clone();
    let numeric_ranges = question.numeric_ranges.clone();
    let check_number_order = question.check_number_order;
    let check_as_regexp = question.check_as_regexp;

    let body = match type_id {
        1 | 2 | 5 => {
            let opts = question.options.clone().unwrap_or_default();
            let items = opts
                .into_iter()
                .enumerate()
                .map(|(i, o)| {
                    let correct = show_answers && o.is_correct == Some(true);
                    let mark = if correct {
                        view! { <Icon name=IconName::CheckCircle /> }.into_any()
                    } else {
                        option_letter(i).into_any()
                    };
                    view! {
                        <li class="opt" class:correct=correct>
                            <span class="mark">{mark}</span>
                            <span>{o.text}</span>
                        </li>
                    }
                })
                .collect_view();
            view! {
                <div>
                    <p class="answer-label">
                        {if type_id == 2 { "Выберите все верные варианты" } else { "Варианты ответа" }}
                    </p>
                    <ul class="options">{items}</ul>
                </div>
            }
            .into_any()
        }
        3 => {
            let opts = question.options.unwrap_or_default();
            let label = if show_answers {
                "Правильный порядок"
            } else {
                "Элементы (ответ скрыт)"
            };
            let mut items: Vec<OptionItem> = opts;
            if show_answers {
                items.sort_by_key(|o| o.correct_position.unwrap_or(i32::MAX));
            }
            let items = items
                .into_iter()
                .enumerate()
                .map(|(i, o)| {
                    let pos = if show_answers {
                        o.correct_position.unwrap_or((i + 1) as i32)
                    } else {
                        (i + 1) as i32
                    };
                    view! {
                        <li class="opt">
                            <span class="pos">{pos}</span>
                            <span>{o.text}</span>
                        </li>
                    }
                })
                .collect_view();
            view! {
                <div>
                    <p class="answer-label">
                        <Icon name=IconName::FormatListNumbered />
                        {label}
                    </p>
                    <ul class="options">{items}</ul>
                </div>
            }
            .into_any()
        }
        4 => {
            let pairs = question.pairs.unwrap_or_default();
            let label = if show_answers {
                "Правильные пары"
            } else {
                "Левая часть (ответ скрыт)"
            };
            let items = pairs
                .into_iter()
                .map(|p| {
                    let right = if show_answers {
                        p.right.clone().unwrap_or_else(|| "—".to_string())
                    } else {
                        "?".to_string()
                    };
                    view! {
                        <div class="pair">
                            <span class="left">{p.left}</span>
                            <span class="arrow">
                                <Icon name=IconName::ArrowForward />
                            </span>
                            <span class:right=show_answers>{right}</span>
                        </div>
                    }
                })
                .collect_view();
            view! {
                <div>
                    <p class="answer-label">{label}</p>
                    <div class="pairs">{items}</div>
                </div>
            }
            .into_any()
        }
        6 => {
            let numeric = question.numeric_answer.clone();
            if !show_answers {
                view! {
                    <div>
                        <p class="answer-label">"Ответ"</p>
                        <p class="answer-hidden">"Скрыт"</p>
                    </div>
                }
                .into_any()
            } else if let Some(ranges) = numeric_ranges {
                let items = ranges
                    .into_iter()
                    .map(|r| {
                        let label = r.label.trim().to_string();
                        let value = if (r.from - r.to).abs() < f64::EPSILON {
                            fmt_num(r.from)
                        } else {
                            format!("от {} до {}", fmt_num(r.from), fmt_num(r.to))
                        };
                        view! {
                            <div class="answer-box">
                                {(!label.is_empty()).then(|| view! { <strong>{format!("{label} ")}</strong> })}
                                {value}
                            </div>
                        }
                    })
                    .collect_view();
                view! {
                    <div>
                        <p class="answer-label">"Правильный ответ"</p>
                        <div class="options">{items}</div>
                        {(!check_number_order.unwrap_or(true)).then(|| {
                            view! { <p class="muted">"Порядок ответов не важен"</p> }
                        })}
                    </div>
                }
                .into_any()
            } else if let Some(n) = numeric {
                view! {
                    <div>
                        <p class="answer-label">"Правильный ответ"</p>
                        <div class="answer-box">
                            "Значение: " <strong>{fmt_num(n.value)}</strong>
                            " (допуск: " {fmt_num(n.tolerance)} ")"
                        </div>
                    </div>
                }
                .into_any()
            } else {
                view! {
                    <div>
                        <p class="answer-label">"Ответ"</p>
                        <p class="answer-hidden">"Нет данных"</p>
                    </div>
                }
                .into_any()
            }
        }
        7 => {
            let answers = text_answers.unwrap_or_else(|| {
                text_answer
                    .map(|s| s.split('\n').map(str::to_string).collect())
                    .unwrap_or_default()
            });
            let items = answers
                .into_iter()
                .map(|a| view! { <div class="answer-box">{a}</div> })
                .collect_view();
            view! {
                <div>
                    <p class="answer-label">"Правильный ответ"</p>
                    {if show_answers {
                        view! {
                            <div class="options">
                                {items}
                                {(check_as_regexp == Some(true)).then(|| {
                                    view! { <p class="muted">"Учитывается как регулярное выражение"</p> }
                                })}
                            </div>
                        }
                        .into_any()
                    } else {
                        view! { <p class="answer-hidden">"Скрыт"</p> }.into_any()
                    }}
                </div>
            }
            .into_any()
        }
        9 => view! {
            <div>
                <p class="answer-label">"Правильное слово"</p>
                {match (show_answers, text_answer) {
                    (true, Some(ans)) => view! { <div class="answer-box">{ans}</div> }.into_any(),
                    _ => view! { <p class="answer-hidden">"Скрыт"</p> }.into_any(),
                }}
            </div>
        }
        .into_any(),
        8 => {
            let hotspot_text = if let Some(regions) = question.hotspot_regions.clone() {
                regions
                    .iter()
                    .enumerate()
                    .map(|(i, points)| {
                        let coords = points
                            .iter()
                            .map(|p| format!("({}, {})", p[0], p[1]))
                            .collect::<Vec<_>>()
                            .join(" → ");
                        format!("Область {}: {}", i + 1, coords)
                    })
                    .collect::<Vec<_>>()
                    .join("; ")
            } else {
                question.hotspot_hex.clone().unwrap_or_default()
            };
            view! {
                <div>
                    <p class="answer-label">"Область ответа"</p>
                    {if show_answers {
                        view! {
                            <div class="answer-box">
                                <code>{hotspot_text}</code>
                            </div>
                        }
                        .into_any()
                    } else {
                        view! { <p class="answer-hidden">"Скрыт"</p> }.into_any()
                    }}
                </div>
            }
            .into_any()
        }
        _ => view! { <p class="muted">"Неизвестный тип вопроса"</p> }.into_any(),
    };

    let type_name = type_label(&kind);
    let image_badge = has_picture.then(|| {
        view! {
            <span class="badge warn">
                <Icon name=IconName::Image />
                "есть рисунок/таблица (WMF, не отображается)"
            </span>
        }
    });
    let points_badge = (points > 0).then(|| {
        view! { <span class="pts">{format!("{points} б.")}</span> }
    });

    view! {
        <article class="card">
            <div class="card-head">
                <span class="num">{format!("#{number}")}</span>
                <span class="badge">{type_name}</span>
                {image_badge}
                {points_badge}
            </div>
            <h3 class="qtext">{q_text}</h3>
            {hint.map(|h| view! { <p class="hint">{h}</p> })}
            {body}
        </article>
    }
}

fn option_letter(idx: usize) -> String {
    let letter = (b'a' + (idx % 26) as u8) as char;
    format!("{letter})")
}

fn fmt_num(v: f64) -> String {
    if v.fract() == 0.0 && v.abs() < 1e15 {
        format!("{}", v as i64)
    } else {
        format!("{v}")
    }
}

#[allow(dead_code)]
fn _unused(options: &[OptionItem]) -> Vec<OptionItem> {
    option_list(options)
}
