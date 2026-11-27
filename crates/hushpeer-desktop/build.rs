fn main() {
    println!("cargo:rerun-if-changed=hushpeer.rc");
    println!("cargo:rerun-if-changed=../../assets/hushpeer.ico");
    #[cfg(target_os = "windows")]
    {
        embed_resource::compile("hushpeer.rc", embed_resource::NONE)
            .manifest_required()
            .unwrap();
    }
}
