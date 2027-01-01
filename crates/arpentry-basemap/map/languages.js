/**
 * The languages the tiles carry names in, beside the name each thing goes by where it is.
 *
 * OpenStreetMap writes what a place is called where it is as `name`, and what it is called
 * elsewhere as `name:<language>`: Genève is `name:de` Genf and `name:ja` ジュネーヴ. The style
 * letters every label with `name`, so a map drawn from it as it is served -- a customer's, the
 * MCP server's -- names each place as its people do. The tiles carry the other names beside it
 * for whoever knows the reader: the page letters each label in the first of the reader's
 * languages the tiles have a name in, and in `name` where they have none.
 *
 * A fixed list rather than every language a feature is named in: OpenStreetMap names a country
 * in two hundred of them, and each is bytes in every tile the country is drawn in. The list is
 * the languages the page already speaks to its readers in, which are the ones its descriptions
 * are written in, and the languages read by the most
 * people beyond Europe that OpenStreetMap names the world's countries and cities in, in a script
 * MapLibre can set. Hindi is not among them: MapLibre lays Devanagari out a letter at a time, so
 * Genève's जिनेवा comes out with its first vowel sign after the consonant it stands before, and
 * a reader who reads Hindi and English is better served in English. A language added here is
 * carried after the next export, and the page draws it without being told.
 *
 * Each is a tag as OpenStreetMap writes it: a language, and for Chinese, which is written in two
 * sets of characters and mapped in both, each set apart as well: `zh-Hans` the simplified
 * characters of the mainland and Singapore, `zh-Hant` the traditional ones of Taiwan and Hong
 * Kong, and `zh` for a place named in one of them only, whichever its mapper wrote (Genève's is
 * traditional, 日內瓦).
 *
 * Every layer that letters a name asks for these as `attributes`, except the streets'. A
 * street's name is its address: it is read off the sign at the corner, written on a letter and
 * typed into a search, and OpenStreetMap translates few, where two languages are official and
 * `name` already holds both (Rue de Morat / Murtengasse) or as a gloss nobody signed (the Avenue
 * de la Paix of Fribourg as Allee des Friedens), which a map cannot tell apart.
 */
export const LANGUAGES = [
    'ar',
    'cs',
    'de',
    'el',
    'en',
    'es',
    'fa',
    'fr',
    'hu',
    'id',
    'it',
    'ja',
    'ko',
    'nl',
    'pl',
    'pt',
    'ro',
    'ru',
    'sv',
    'tr',
    'uk',
    'vi',
    'zh',
    'zh-Hans',
    'zh-Hant',
];

/**
 * The tags the names are carried under, `name:de` and the rest, for a layer to ask for as its
 * `attributes`. Asked for and not drawn with: the style draws `name`. So they are carried where
 * the layer draws, and every feature of its source layer carries those it has there, whichever
 * layer draws it: a point of interest shares its source layer with the places.
 */
export const TRANSLATIONS = LANGUAGES.map((language) => `name:${language}`);
