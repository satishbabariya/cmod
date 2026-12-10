// Compiled parts of abseil: strings, container (hashing), time, synchronization.
#include <absl/container/flat_hash_map.h>
#include <absl/strings/str_cat.h>
#include <absl/strings/str_join.h>
#include <absl/strings/str_split.h>
#include <absl/synchronization/mutex.h>
#include <absl/time/time.h>
#include <cstdio>
#include <string>
#include <vector>
int main() {
    std::vector<std::string> parts = absl::StrSplit("a,b,c", ',');
    absl::flat_hash_map<std::string, int> m;
    for (const auto& p : parts) m[p] = static_cast<int>(p[0]);
    absl::Mutex mu;
    int sum = 0;
    {
        absl::MutexLock lock(&mu);
        for (const auto& [k, v] : m) sum += v;
    }
    std::string out = absl::StrCat("abseil: ", absl::StrJoin(parts, "+"), " ", sum, " ",
                                   absl::FormatDuration(absl::Seconds(90)));
    std::puts(out.c_str());
    return 0;
}
