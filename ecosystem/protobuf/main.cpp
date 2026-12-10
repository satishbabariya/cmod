// protobuf-lite: an arena and a varint and string round trip through the
// coded streams, all compiled into the library.
#include <google/protobuf/arena.h>
#include <google/protobuf/io/coded_stream.h>
#include <google/protobuf/io/zero_copy_stream_impl_lite.h>
#include <cstdint>
#include <cstdio>
#include <string>
int main() {
    google::protobuf::Arena arena;
    auto* s = google::protobuf::Arena::Create<std::string>(&arena, "arena");
    std::string buffer;
    {
        google::protobuf::io::StringOutputStream raw(&buffer);
        google::protobuf::io::CodedOutputStream out(&raw);
        out.WriteVarint64(300);
        out.WriteVarint32(static_cast<uint32_t>(s->size()));
        out.WriteString(*s);
    }
    google::protobuf::io::ArrayInputStream raw(buffer.data(), static_cast<int>(buffer.size()));
    google::protobuf::io::CodedInputStream in(&raw);
    uint64_t n = 0;
    uint32_t len = 0;
    std::string back;
    bool ok = in.ReadVarint64(&n) && in.ReadVarint32(&len) && in.ReadString(&back, len);
    std::printf("protobuf: %d %llu %s %zu\n", ok, static_cast<unsigned long long>(n), back.c_str(),
                buffer.size());
    return 0;
}
