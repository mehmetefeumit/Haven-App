fn main() {
    println!("cargo:rerun-if-changed=native/sqlite3_trace_v2.c");
    cc::Build::new()
        .file("native/sqlite3_trace_v2.c")
        // Whole: nothing in this crate refers to the symbol, so GNU ld would
        // otherwise leave it out, which fails the link or, in a build that lost
        // -DSQLITE_OMIT_TRACE, links SQLCipher's own tracer with no error.
        .link_lib_modifier("+whole-archive")
        .compile("haven_sqlite3_trace_v2");
}
