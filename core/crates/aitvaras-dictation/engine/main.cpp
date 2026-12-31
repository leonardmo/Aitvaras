// The speech engine as a program of its own (src/engine.rs has what it is
// asked and answers). It knows one model file and its input, opens nothing
// else, and says nothing about what it heard but the answer.

#include "parakeet.h"

#include <cstdint>
#include <cstdio>
#include <string>
#include <thread>
#include <unistd.h>
#include <vector>

namespace {

// More than src/pieces.rs ever sends at once.
constexpr uint64_t kMostBytes = 60 * 2 * PARAKEET_SAMPLE_RATE;
// Less than this is filled up with silence.
constexpr size_t kLeastSamples = PARAKEET_SAMPLE_RATE;

// As one line of JSON. Whether it is valid UTF-8 is for the reader to check.
std::string json(const std::string & text) {
    std::string line = "{\"text\":\"";
    for (const char c : text) {
        if (static_cast<unsigned char>(c) < 0x20) {
            line += ' ';
        } else {
            if (c == '"' || c == '\\') {
                line += '\\';
            }
            line += c;
        }
    }
    return line + "\"}\n";
}

bool say(const std::string & line) {
    return fwrite(line.data(), 1, line.size(), stdout) == line.size() && fflush(stdout) == 0;
}

bool transcribe(parakeet_context * context, std::vector<float> & samples, std::string & text) {
    if (samples.size() < kLeastSamples) {
        samples.resize(kLeastSamples, 0.0f);
    }
    parakeet_full_params params = parakeet_full_default_params(PARAKEET_SAMPLING_GREEDY);
    const unsigned cores = std::thread::hardware_concurrency();
    params.n_threads = cores > 6 ? 6 : cores > 1 ? static_cast<int>(cores) : 1;
    if (parakeet_full(context, params, samples.data(), static_cast<int>(samples.size())) != 0) {
        return false;
    }
    for (int i = 0; i < parakeet_full_n_segments(context); i++) {
        text += parakeet_full_get_segment_text(context, i);
    }
    return true;
}

int run(const char * model) {
    parakeet_log_set([](ggml_log_level, const char *, void *) {}, nullptr);
    parakeet_context * context =
        parakeet_init_from_file_with_params(model, parakeet_context_default_params());
    if (context == nullptr) {
        return 1;
    }
    // The first run also prepares the graphics chip, while the user speaks.
    std::vector<float> silence;
    std::string nothing;
    if (!transcribe(context, silence, nothing) || !say("ready\n")) {
        return 1;
    }
    for (;;) {
        uint8_t size[8];
        if (fread(size, 1, sizeof size, stdin) != sizeof size) {
            return 0;
        }
        uint64_t bytes = 0;
        for (int i = 7; i >= 0; i--) {
            bytes = bytes << 8 | size[i];
        }
        if (bytes > kMostBytes || bytes % 2 != 0) {
            return 1;
        }
        std::vector<uint8_t> sound(bytes);
        if (fread(sound.data(), 1, sound.size(), stdin) != sound.size()) {
            return 0;
        }
        std::vector<float> samples(bytes / 2);
        for (size_t i = 0; i < samples.size(); i++) {
            const auto sample = static_cast<int16_t>(sound[2 * i] | sound[2 * i + 1] << 8);
            samples[i] = static_cast<float>(sample) / 32768.0f;
        }
        std::string text;
        if (!transcribe(context, samples, text) || !say(json(text))) {
            return 1;
        }
    }
}

}  // namespace

int main(int argc, char ** argv) {
    // Without the engine's own tidying up: the system takes everything back.
    _exit(argc == 2 ? run(argv[1]) : 2);
}
