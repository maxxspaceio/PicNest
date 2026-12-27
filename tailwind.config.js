/** @type {import('tailwindcss').Config} */
export default {
  content: ["./index.html", "./src/**/*.{js,ts,jsx,tsx}"],
  theme: { extend: {
    colors: {
      brand: { DEFAULT:"#007AFF",50:"#e8f2ff",100:"#d6e9ff",500:"#007AFF",600:"#007AFF",700:"#0066D6" },
      ink:"#1D1D1F", secondary:"#86868B", mist:"#F5F5F7",
    },
    fontFamily:{sans:["-apple-system",'"SF Pro Text"','"PingFang SC"','"Microsoft YaHei"','"Noto Sans SC"',"sans-serif"]},
  }},
  plugins: [],
};
