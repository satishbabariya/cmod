// spdlog built as a compiled library over the fmt port (SPDLOG_FMT_EXTERNAL).
// The port passes both definitions to this program (public_defines, ADR 0008):
// without them it would build spdlog header-only, over spdlog's bundled fmt,
// and never call the library.
#include <spdlog/spdlog.h>
#if !defined(SPDLOG_COMPILED_LIB) || !defined(SPDLOG_FMT_EXTERNAL)
#error "spdlog's definitions did not reach this program: it would not call the library"
#endif
int main() {
    spdlog::set_pattern("%l %v");
    spdlog::info("spdlog: {:>5}|", 42);
    spdlog::warn("spdlog: {}", "warned");
    return 0;
}
