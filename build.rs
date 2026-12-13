fn main() {
    println!("cargo:rerun-if-changed=data");
    glib_build_tools::compile_resources(&["data"], "data/resources.gresource.xml", "frigatectrl.gresource");
    // Webp pictures (review thumbnails, preview frames): the phone's own libwebp decodes them.
    println!("cargo:rustc-link-lib=dylib=webp");
}
