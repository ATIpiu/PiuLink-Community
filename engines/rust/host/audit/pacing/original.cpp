#include <cstdint>
#include <iostream>
struct PlPacing { uint32_t per_ms, batch, group, sent; };
extern "C" bool pl_pacing_init(PlPacing *, size_t);
extern "C" bool pl_pacing_due(PlPacing *, uint32_t, bool, int64_t *);
extern "C" int64_t pl_pacing_end(const PlPacing *);
int main(int argc, char **argv) {
    if (argc < 3) return 2;
    PlPacing state{};
    if (!pl_pacing_init(&state, std::stoul(argv[1]))) { std::cout << "invalid\n"; return 0; }
    for (int block = 2; block < argc; ++block) {
        auto count = std::stoul(argv[block]);
        uint32_t first = 0;
        for (uint32_t end = 1; end <= count; ++end) {
            int64_t due = -1;
            if (pl_pacing_due(&state, end-first, end==count, &due)) {
                std::cout << end-first << ' ' << due << '\n';
                first = end;
            }
        }
        std::cout << "end " << pl_pacing_end(&state) << '\n';
    }
}
