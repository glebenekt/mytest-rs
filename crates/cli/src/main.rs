use std::error::Error;

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let in_file = args
        .first()
        .cloned()
        .unwrap_or_else(|| "test.mtf".to_string());
    let out_file = args
        .get(1)
        .cloned()
        .unwrap_or_else(|| "result_clean.json".to_string());

    if let Err(err) = run(&in_file, &out_file) {
        eprintln!("Ошибка: {err}");
        std::process::exit(1);
    }
}

fn run(in_file: &str, out_file: &str) -> Result<(), Box<dyn Error>> {
    let raw = std::fs::read(in_file)?;
    let result = mytest_core::parse_mtf(&raw)?;
    let json = serde_json::to_string_pretty(&result)?;
    std::fs::write(out_file, json)?;

    println!(
        "[+] Успешно распарсено вопросов: {} из {}",
        result.questions.len(),
        result.questions_count
    );
    println!("[+] Сохранено в {out_file}");
    Ok(())
}
