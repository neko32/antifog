// Tanuneko Lab. Tailwind preset
// 使い方: tailwind.config.js で  presets: [require('./tailwind.preset.js')]
module.exports = {
  theme: {
    extend: {
      colors: {
        tn: {
          primary: '#7297c5',
          'primary-dark': '#5a7ba5',
          text: '#1a1a1a',
          'text-light': '#666666',
          'text-lighter': '#999999',
          bg: '#ffffff',
          'bg-light': '#f8f8f8',
          border: '#e5e5e5',
        },
      },
      fontFamily: {
        sans: ['-apple-system', 'BlinkMacSystemFont', '"Segoe UI"', 'Roboto', '"Helvetica Neue"', 'Arial', 'sans-serif'],
      },
      fontSize: {
        'tn-display': ['64px', { lineHeight: '1.1', letterSpacing: '-0.03em', fontWeight: '300' }],
        'tn-hero': ['60px', { lineHeight: '1.1', letterSpacing: '-0.03em', fontWeight: '300' }],
        'tn-h2': ['48px', { letterSpacing: '-0.02em', fontWeight: '300' }],
        'tn-h3': ['24px', { letterSpacing: '-0.01em', fontWeight: '400' }],
        'tn-lead': ['20px', { lineHeight: '1.6' }],
        'tn-body': ['16px', { lineHeight: '1.7' }],
        'tn-sm': ['15px', { lineHeight: '1.7' }],
        'tn-tag': ['12px', { letterSpacing: '0.05em' }],
      },
      maxWidth: { 'tn-container': '1200px', 'tn-content': '800px' },
      spacing: { 15: '60px', 25: '100px', 30: '120px' },
      borderRadius: { tn: '0', 'tn-img': '6px' },
      boxShadow: { 'tn-sm': '0 2px 6px rgba(0,0,0,0.06)', 'tn-lg': '0 10px 40px rgba(0,0,0,0.6)' },
      screens: { 'tn-sm': '480px', 'tn-md': '768px', 'tn-lg': '1024px' },
    },
  },
};
