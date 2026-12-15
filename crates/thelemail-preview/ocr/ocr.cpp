#include <tesseract/baseapi.h>

#include <cstring>
#include <map>
#include <string>
#include <vector>

#if defined(_WIN32)
#define OCR_EXPORT extern "C" __declspec(dllexport)
#else
#define OCR_EXPORT extern "C" __attribute__((visibility("default")))
#endif

namespace {

const char *const DATAPATH = "/tessdata/";

std::map<std::string, std::vector<char>> &files() {
  static std::map<std::string, std::vector<char>> held;
  return held;
}

bool reader(const char *filename, std::vector<char> *data) {
  auto found = files().find(filename);
  if (found == files().end()) {
    return false;
  }
  *data = found->second;
  return true;
}

}

OCR_EXPORT int thelemail_ocr_add(const char *lang, const unsigned char *data, size_t len) {
  try {
    std::string name = std::string(DATAPATH) + lang + ".traineddata";
    files()[name] = std::vector<char>(reinterpret_cast<const char *>(data),
                                      reinterpret_cast<const char *>(data) + len);
    return 0;
  } catch (...) {
    return -1;
  }
}

OCR_EXPORT void *thelemail_ocr_open(const char *langs) {
  try {
    auto *api = new tesseract::TessBaseAPI();
    if (api->Init(DATAPATH, 0, langs, tesseract::OEM_LSTM_ONLY, nullptr, 0, nullptr, nullptr,
                  false, reader) != 0) {
      delete api;
      return nullptr;
    }
    return api;
  } catch (...) {
    return nullptr;
  }
}

OCR_EXPORT int thelemail_ocr_read(void *handle, const unsigned char *gray, int width, int height,
                                  int dpi, char **text, int *confidence) {
  if (handle == nullptr || gray == nullptr || width <= 0 || height <= 0 || text == nullptr ||
      confidence == nullptr) {
    return -1;
  }
  auto *api = static_cast<tesseract::TessBaseAPI *>(handle);
  try {
    api->SetVariable("user_defined_dpi", std::to_string(dpi).c_str());
    api->SetImage(gray, width, height, 1, width);
    if (api->Recognize(nullptr) != 0) {
      api->Clear();
      return -1;
    }
    char *out = api->GetUTF8Text();
    int mean = api->MeanTextConf();
    api->Clear();
    if (out == nullptr) {
      return -1;
    }
    *text = out;
    *confidence = mean;
    return 0;
  } catch (...) {
    api->Clear();
    return -1;
  }
}

OCR_EXPORT void thelemail_ocr_free(char *text) { delete[] text; }

OCR_EXPORT void thelemail_ocr_close(void *handle) {
  auto *api = static_cast<tesseract::TessBaseAPI *>(handle);
  if (api == nullptr) {
    return;
  }
  try {
    api->End();
  } catch (...) {
  }
  delete api;
}
