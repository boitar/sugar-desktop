include!("../../tools/local_catalogs.rs");

fn main() {
    embed_local_catalogs(&[
        ("event-text-orders.json", "[]"),
        (
            "item-ocr-text.json",
            r#"{"cards":[],"simplifiedChars":{},"gearEffects":[],"maskBodies":[],"maskMarks":[]}"#,
        ),
        ("patterns.json", "{}"),
        ("power_receipts.json", r#"{"templates":[]}"#),
        ("treasury-prompt-v3-111.json", "[]"),
        ("mask-ocr-patterns.json", "[]"),
    ]);
    // Older local bundles can still route by the visible S4 reward type alone.
    let name = "s4-reflections.json";
    let target = PathBuf::from(env::var_os("OUT_DIR").unwrap()).join(name);
    if let Some(source) =
        env::var_os("SUGAR_LOCAL_CATALOGS").map(|root| PathBuf::from(root).join(name))
    {
        println!("cargo:rerun-if-changed={}", source.display());
        if source.is_file() {
            fs::copy(source, target).expect("read local S4 title index");
            return;
        }
    }
    fs::write(target, "{}").expect("empty S4 title index");
}
