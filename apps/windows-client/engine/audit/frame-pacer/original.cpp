#include <cassert>
#include <deque>
#include <iostream>
#include <string>
#include <string_view>

#include "constants.inc"

template <typename T>
class Queue : public std::deque<T> {
public:
  int count() const { return static_cast<int>(this->size()); }
  void enqueue(T item) { this->push_back(item); }
  T dequeue() {
    auto item = this->front();
    this->pop_front();
    return item;
  }
};

struct AVFrame {
  int id;
};

void av_frame_free(AVFrame **frame) {
  std::cout << ' ' << (*frame)->id;
  delete *frame;
  *frame = nullptr;
}

void before_enqueue(Queue<AVFrame *> &queue) {
#define SDL_assert(cond) assert(cond)
#include "enqueue.inc"
}

struct Original {
  Queue<AVFrame *> m_PacingQueue;
  Queue<AVFrame *> m_RenderQueue;
  Queue<int> m_PacingQueueHistory;
  Queue<int> m_RenderQueueHistory;
  const int m_MaxVideoFps;
  const int m_DisplayFps;
  const int m_RendererAttributes;
  static constexpr int RENDERER_ATTRIBUTE_NO_BUFFERING = 1;

  int vsync_target() {
#include "vsync.inc"
    return frameDropTarget;
  }

  int render_target() {
#include "render.inc"
    return frameDropTarget;
  }
};

int main(int argc, char **argv) {
  if (argc != 5) {
    return 1;
  }
  Original pacer {{}, {}, {}, {}, std::stoi(argv[1]), std::stoi(argv[2]),
                  std::string_view(argv[3]) == "no-buffer"};
  const bool pacing = std::string_view(argv[3]) == "vsync";
  auto &queue = pacing ? pacer.m_PacingQueue : pacer.m_RenderQueue;
  for (int timeUntilNextVsyncMillis : {-1, 0, 1, 2, 3, 4, 8, 16, 20, 100}) {
#define SDL_max(a, b) ((a) > (b) ? (a) : (b))
    std::cout << ' ' << (
#include "wait.inc"
    );
  }
  std::cout << '\n';
  int next = 0;
  for (char action : std::string_view(argv[4])) {
    if (action == '+') {
      std::cout << '+';
      before_enqueue(queue);
      queue.enqueue(new AVFrame {++next});
    } else if (action == '-') {
      std::cout << '-';
      if (!queue.empty()) {
        auto frame = queue.dequeue();
        av_frame_free(&frame);
      }
    } else {
      const int target = pacing ? pacer.vsync_target() : pacer.render_target();
      std::cout << '=' << target;
      while (queue.count() > target) {
        auto frame = queue.dequeue();
        av_frame_free(&frame);
      }
    }
    std::cout << ':' << queue.count() << '\n';
  }
  std::cout << "end";
  while (!queue.empty()) {
    auto frame = queue.dequeue();
    av_frame_free(&frame);
  }
  std::cout << '\n';
}
