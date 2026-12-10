// spdlog built as a compiled library over the fmt port (SPDLOG_FMT_EXTERNAL).
#include <spdlog/spdlog.h>
int main() {
    spdlog::set_pattern("%l %v");
    spdlog::info("spdlog: {:>5}|", 42);
    spdlog::warn("spdlog: {}", "warned");
    return 0;
}
