/** @type {import('tailwindcss').Config} */
export default {
  content: ["./header.html", "./log.html", "./cards.html", "./src/**/*.{ts,tsx}"],
  theme: {
    extend: {
      colors: {
        // bảng màu kiểu Hextech
        hx: {
          gold: "#C8AA6E",
          goldhi: "#F0E6D2",
          golddim: "#785A28",
          blue: "#0AC8B9",
          ink: "#010A13",
          navy: "#091428",
        },
        ent: {
          item: "#FFD700",
          champion: "#58D6FF",
          objective: "#FF5C7A",
          spell: "#7CFF8A",
        },
      },
      fontFamily: {
        // thẻ lõi (giữ như cũ)
        ui: ['"Segoe UI Variable Text"', '"Segoe UI"', "Tahoma", "sans-serif"],
        // hình tròn/menu/log: SF Pro nếu có, không thì phông hệ thống (Windows: Segoe UI Variable)
        sys: ['"SF Pro Text"', "system-ui", '"Segoe UI Variable Text"', '"Segoe UI"', "sans-serif"],
        mono: ['"Cascadia Mono"', "Consolas", "monospace"],
      },
    },
  },
  plugins: [],
};
