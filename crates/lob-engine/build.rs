fn main() {
    println!("cargo:rerun-if-changed=c/lob_ladder.h");
    println!("cargo:rerun-if-changed=c/lob_ladder.c");

    let mut build = cc::Build::new();
    build.file("c/lob_ladder.c").include("c").std("c17");

    let compiler = build.get_compiler();
    if compiler.is_like_gnu() || compiler.is_like_clang() {
        build
            .flag("-Wall")
            .flag("-Wextra")
            .flag("-Werror")
            .flag("-pedantic");
    } else if compiler.is_like_msvc() {
        build.flag("/W4").flag("/WX");
    }

    build.compile("lob_ladder");
}
