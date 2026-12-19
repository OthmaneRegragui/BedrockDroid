fn main() {
    println!("cargo:rerun-if-changed=assets/bedrockdroid.rc");
    println!("cargo:rerun-if-changed=../bdgui/assets/bedrockdroid.ico");
    embed_resource::compile("assets/bedrockdroid.rc", embed_resource::NONE)
        .manifest_optional()
        .expect("could not embed the Windows icon resource");
}
