export const MIRRORS = [
  {
    id: "edgeone",
    name: "EdgeOne 加速",
    host: "edgeone.gh-proxy.org",
    prefix: "https://edgeone.gh-proxy.org/",
    verified: true,
  },
  {
    id: "hk",
    name: "香港加速",
    host: "hk.gh-proxy.org",
    prefix: "https://hk.gh-proxy.org/",
    verified: true,
  },
  {
    id: "cdn",
    name: "全球 CDN",
    host: "cdn.gh-proxy.org",
    prefix: "https://cdn.gh-proxy.org/",
    verified: true,
  },
  {
    id: "gh-proxy",
    name: "主加速镜像",
    host: "gh-proxy.org",
    prefix: "https://gh-proxy.org/",
    verified: true,
  },
  {
    id: "gh-proxy-com",
    name: "备用镜像 1",
    host: "gh-proxy.com",
    prefix: "https://gh-proxy.com/",
    verified: true,
  },
  {
    id: "fastgit",
    name: "备用镜像 2",
    host: "fastgit.cc",
    prefix: "https://fastgit.cc/",
    verified: true,
  },
  {
    id: "direct",
    name: "GitHub 直连",
    host: "github.com",
    prefix: "",
    verified: false,
    direct: true,
  },
];

export function mirrorUrl(mirror, originUrl) {
  return mirror?.prefix ? mirror.prefix + originUrl : originUrl;
}
