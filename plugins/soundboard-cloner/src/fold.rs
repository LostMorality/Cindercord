//! Letters behind an accent or a font, as `String.prototype.normalize("NFKD")`
//! takes them apart, for those that come to ASCII.

/// The first of a run of code points, and the letter each comes to.
const LETTERS: &[(u32, &str)] = &[
   (0x00AA, "a"),
   (0x00B2, "23"),
   (0x00B9, "1o"),
   (0x00C0, "AAAAAA"),
   (0x00C7, "CEEEEIIII"),
   (0x00D1, "NOOOOO"),
   (0x00D9, "UUUUY"),
   (0x00E0, "aaaaaa"),
   (0x00E7, "ceeeeiiii"),
   (0x00F1, "nooooo"),
   (0x00F9, "uuuuy"),
   (0x00FF, "yAaAaAaCcCcCcCcDd"),
   (0x0112, "EeEeEeEeEeGgGgGgGgHh"),
   (0x0128, "IiIiIiIiI"),
   (0x0134, "JjKk"),
   (0x0139, "LlLlLl"),
   (0x0143, "NnNnNn"),
   (0x014C, "OoOoOo"),
   (0x0154, "RrRrRrSsSsSsSsTtTt"),
   (0x0168, "UuUuUuUuUuUuWwYyYZzZzZzs"),
   (0x01A0, "Oo"),
   (0x01AF, "Uu"),
   (0x01CD, "AaIiOoUuUuUuUuUu"),
   (0x01DE, "AaAa"),
   (0x01E6, "GgKkOoOo"),
   (0x01F0, "j"),
   (0x01F4, "Gg"),
   (0x01F8, "NnAa"),
   (0x0200, "AaAaEeEeIiIiOoOoRrRrUuUuSsTt"),
   (0x021E, "Hh"),
   (0x0226, "AaEeOoOoOoOoYy"),
   (0x02B0, "h"),
   (0x02B2, "jr"),
   (0x02B7, "wy"),
   (0x02E1, "lsx"),
   (0x1D2C, "A"),
   (0x1D2E, "B"),
   (0x1D30, "DE"),
   (0x1D33, "GHIJKLMN"),
   (0x1D3C, "O"),
   (0x1D3E, "PRTUWa"),
   (0x1D47, "bde"),
   (0x1D4D, "g"),
   (0x1D4F, "km"),
   (0x1D52, "o"),
   (0x1D56, "ptu"),
   (0x1D5B, "v"),
   (0x1D62, "iruv"),
   (0x1D9C, "c"),
   (0x1DA0, "f"),
   (0x1DBB, "z"),
   (
      0x1E00,
      "AaBbBbBbCcDdDdDdDdDdEeEeEeEeEeFfGgHhHhHhHhHhIiIiKkKkKkLlLlLlLlMm",
   ),
   (
      0x1E40,
      "MmMmNnNnNnNnOoOoOoOoPpPpRrRrRrRrSsSsSsSsSsTtTtTtTtUuUuUuUuUuVvVv",
   ),
   (0x1E80, "WwWwWwWwWwXxXxYyZzZzZzhtwy"),
   (0x1E9B, "s"),
   (
      0x1EA0,
      "AaAaAaAaAaAaAaAaAaAaAaAaEeEeEeEeEeEeEeEeIiIiOoOoOoOoOoOoOoOoOoOo",
   ),
   (0x1EE0, "OoOoUuUuUuUuUuUuUuYyYyYyYy"),
   (0x2070, "0i"),
   (0x2074, "456789"),
   (0x207F, "n0123456789"),
   (0x2090, "aeox"),
   (0x2095, "hklmnpst"),
   (0x2102, "C"),
   (0x210A, "gHHHh"),
   (0x2110, "IILl"),
   (0x2115, "N"),
   (0x2119, "PQRRR"),
   (0x2124, "Z"),
   (0x2128, "Z"),
   (0x212A, "KABC"),
   (0x212F, "eEF"),
   (0x2133, "Mo"),
   (0x2139, "i"),
   (0x2145, "Ddeij"),
   (0x2160, "I"),
   (0x2164, "V"),
   (0x2169, "X"),
   (0x216C, "LCDMi"),
   (0x2174, "v"),
   (0x2179, "x"),
   (0x217C, "lcdm"),
   (0x2460, "123456789"),
   (
      0x24B6,
      "ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0",
   ),
   (0x2C7C, "jV"),
   (0xA7F2, "CFQ"),
   (0xFE63, "-"),
   (0xFF0D, "-"),
   (0xFF10, "0123456789"),
   (0xFF21, "ABCDEFGHIJKLMNOPQRSTUVWXYZ"),
   (0xFF41, "abcdefghijklmnopqrstuvwxyz"),
   (0x1_07A5, "q"),
   (
      0x1_D400,
      "ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyzABCDEFGHIJKL",
   ),
   (0x1_D440, "MNOPQRSTUVWXYZabcdefg"),
   (
      0x1_D456,
      "ijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrst",
   ),
   (0x1_D496, "uvwxyzA"),
   (0x1_D49E, "CD"),
   (0x1_D4A2, "G"),
   (0x1_D4A5, "JK"),
   (0x1_D4A9, "NOPQ"),
   (0x1_D4AE, "STUVWXYZabcd"),
   (0x1_D4BB, "f"),
   (0x1_D4BD, "hijklmn"),
   (
      0x1_D4C5,
      "pqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyzA",
   ),
   (0x1_D505, "B"),
   (0x1_D507, "DEFG"),
   (0x1_D50D, "JKLMNOPQ"),
   (0x1_D516, "STUVWXY"),
   (0x1_D51E, "abcdefghijklmnopqrstuvwxyzAB"),
   (0x1_D53B, "DEFG"),
   (0x1_D540, "IJKLM"),
   (0x1_D546, "O"),
   (0x1_D54A, "STUVWXY"),
   (
      0x1_D552,
      "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijkl",
   ),
   (
      0x1_D592,
      "mnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwx",
   ),
   (
      0x1_D5D2,
      "yzABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyzABCDEFGHIJ",
   ),
   (
      0x1_D612,
      "KLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUV",
   ),
   (
      0x1_D652,
      "WXYZabcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZabcdefgh",
   ),
   (0x1_D692, "ijklmnopqrstuvwxyz"),
   (
      0x1_D7CE,
      "01234567890123456789012345678901234567890123456789",
   ),
   (0x1_F12B, "CR"),
   (0x1_F130, "ABCDEFGHIJKLMNOPQRSTUVWXYZ"),
   (0x1_FBF0, "0123456789"),
];

/// Runs whose code points come to several letters each, with `_` for what is
/// none.
const SPELLED: &[(u32, &str)] = &[
   (0x00BC, "1_4 1_2 3_4"),
   (0x0132, "IJ ij"),
   (0x013F, "L_ l_"),
   (0x0149, "_n"),
   (0x01C4, "DZ Dz dz LJ Lj lj NJ Nj nj"),
   (0x01F1, "DZ Dz dz"),
   (0x1E9A, "a_"),
   (0x20A8, "Rs"),
   (0x2100, "a_c a_s"),
   (0x2103, "_C"),
   (0x2105, "c_o c_u"),
   (0x2109, "_F"),
   (0x2116, "No"),
   (0x2120, "SM TEL TM"),
   (0x213B, "FAX"),
   (
      0x2150,
      "1_7 1_9 1_10 1_3 2_3 1_5 2_5 3_5 4_5 1_6 5_6 1_8 3_8 5_8 7_8",
   ),
   (0x215F, "1_"),
   (0x2161, "II III IV"),
   (0x2165, "VI VII VIII IX"),
   (0x216A, "XI XII"),
   (0x2171, "ii iii iv"),
   (0x2175, "vi vii viii ix"),
   (0x217A, "xi xii"),
   (0x2189, "0_3"),
   (
      0x2469,
      "10 11 12 13 14 15 16 17 18 19 20 _1_ _2_ _3_ _4_ _5_ _6_ _7_",
   ),
   (
      0x247B,
      "_8_ _9_ _10_ _11_ _12_ _13_ _14_ _15_ _16_ _17_ _18_ _19_ _20_",
   ),
   (
      0x2488,
      "1_ 2_ 3_ 4_ 5_ 6_ 7_ 8_ 9_ 10_ 11_ 12_ 13_ 14_ 15_ 16_ 17_ 18_",
   ),
   (
      0x249A,
      "19_ 20_ _a_ _b_ _c_ _d_ _e_ _f_ _g_ _h_ _i_ _j_ _k_ _l_ _m_ _n_",
   ),
   (0x24AA, "_o_ _p_ _q_ _r_ _s_ _t_ _u_ _v_ _w_ _x_ _y_ _z_"),
   (0x3250, "PTE 21 22 23 24 25 26 27 28 29 30 31 32 33 34 35"),
   (
      0x32B1,
      "36 37 38 39 40 41 42 43 44 45 46 47 48 49 50 1_ 2_ 3_ 4_ 5_ 6_",
   ),
   (0x32C6, "7_ 8_ 9_ 10_ 11_ 12_ Hg erg eV LTD"),
   (
      0x3358,
      "0_ 1_ 2_ 3_ 4_ 5_ 6_ 7_ 8_ 9_ 10_ 11_ 12_ 13_ 14_ 15_ 16_ 17_",
   ),
   (
      0x336A,
      "18_ 19_ 20_ 21_ 22_ 23_ 24_ hPa da AU bar oV pc dm dm2 dm3 IU",
   ),
   (
      0x3380,
      "pA nA _A mA kA KB MB GB cal kcal pF nF _F _g mg kg Hz kHz MHz",
   ),
   (
      0x3393,
      "GHz THz _l ml dl kl fm nm _m mm cm km mm2 cm2 m2 km2 mm3 cm3",
   ),
   (
      0x33A5,
      "m3 km3 m_s m_s2 Pa kPa MPa GPa rad rad_s rad_s2 ps ns _s ms pV",
   ),
   (
      0x33B5,
      "nV _V mV kV MV pW nW _W mW kW MW k_ M_ a_m_ Bq cc cd C_kg Co_",
   ),
   (
      0x33C8,
      "dB Gy ha HP in KK KM kt lm ln log lx mb mil mol PH p_m_ PPM PR",
   ),
   (
      0x33DB,
      "sr Sv Wb V_m A_m 1_ 2_ 3_ 4_ 5_ 6_ 7_ 8_ 9_ 10_ 11_ 12_ 13_ 14_",
   ),
   (
      0x33EE,
      "15_ 16_ 17_ 18_ 19_ 20_ 21_ 22_ 23_ 24_ 25_ 26_ 27_ 28_ 29_ 30_",
   ),
   (0x33FE, "31_ gal"),
   (0xFB00, "ff fi fl ffi ffl st st"),
   (0x1_F100, "0_ 0_ 1_ 2_ 3_ 4_ 5_ 6_ 7_ 8_ 9_"),
   (
      0x1_F110,
      "_A_ _B_ _C_ _D_ _E_ _F_ _G_ _H_ _I_ _J_ _K_ _L_ _M_ _N_ _O_ _P_",
   ),
   (0x1_F120, "_Q_ _R_ _S_ _T_ _U_ _V_ _W_ _X_ _Y_ _Z_ _S_"),
   (0x1_F12D, "CD WZ"),
   (0x1_F14A, "HV MV SD SS PPV WC"),
   (0x1_F16A, "MC MD MR"),
   (0x1_F190, "DJ"),
];

/// What `ch` comes to without its accents, an accent on its own to nothing.
/// None where that has no ASCII letter.
pub fn fold(ch: char) -> Option<&'static str> {
   let code = u32::from(ch);
   if (0x0300..=0x036F).contains(&code) {
      return Some("");
   }
   let at = |start: u32| code.checked_sub(start).map(|at| at as usize);
   LETTERS
      .iter()
      .find_map(|&(start, letters)| {
         let at = at(start)?;
         letters.get(at..=at)
      })
      .or_else(|| {
         SPELLED
            .iter()
            .find_map(|&(start, words)| words.split(' ').nth(at(start)?))
      })
}
