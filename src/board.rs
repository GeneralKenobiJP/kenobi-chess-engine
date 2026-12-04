//! Board representation and FEN utility
//! Defines the Board struct that holds all the information about current situation on the board
//! i.e. bitboards, active player, castling rights, en passant possibility, etc.
//! Uses little-endianness, e.g. h1-a1, ..., h8-a8
//! Defines some methods for board
//! Implements FEN utility that allows to convert input FEN string into attributes of Board

use std::cmp::max;
use num_traits::FromPrimitive;
use scanner_rust::ScannerStr;
use crate::evaluation::{NEGATIVE_INFINITY, POSITIVE_INFINITY};
use crate::piece::Piece;
use crate::piece::Colour;
use crate::piece::Colour::{BLACK, WHITE};
use crate::zobrist::{zobrist_hash, ZOBRIST_TABLE};

pub const START_POSITION: &str = "rnbqkbnr/pppppppp/8/8/8/8/PPPPPPPP/RNBQKBNR w KQkq - 0 1";
pub const UPPER_RANK_LOWEST_TILE: u8 = 56;
pub const LOWER_RANK_HIGHEST_TILE: u8 = 7;
pub const NOT_FILE_A_MASK: u64 = 0b0111111101111111011111110111111101111111011111110111111101111111;
pub const NOT_FILE_H_MASK: u64 = 0b1111111011111110111111101111111011111110111111101111111011111110;
pub const FILE_1_MASK: u64 = 0x00000000000000FF;
pub const FILE_8_MASK: u64 = 0xFF00000000000000;
pub const CASTLE_WHITE_KINGSIDE_MASK: u64 =  0xFFFFFFFFFFFFFFF0;
pub const CASTLE_WHITE_QUEENSIDE_MASK: u64 = 0xFFFFFFFFFFFFFF07;
pub const CASTLE_BLACK_KINGSIDE_MASK: u64 =  0xF0FFFFFFFFFFFFFF;
pub const CASTLE_BLACK_QUEENSIDE_MASK: u64 = 0x07FFFFFFFFFFFFFF;
pub const CASTLE_WHITE_KINGSIDE_FLAGS: [u64; 2] = [0x0000000000000002, 0x0000000000000004];
pub const CASTLE_WHITE_QUEENSIDE_FLAGS: [u64; 2] = [0x0000000000000020, 0x0000000000000010];
pub const CASTLE_BLACK_KINGSIDE_FLAGS: [u64; 2] = [0x0200000000000000, 0x0400000000000000];
pub const CASTLE_BLACK_QUEENSIDE_FLAGS: [u64; 2] = [0x2000000000000000, 0x1000000000000000];
pub const UNCASTLE_WHITE_KINGSIDE_FLAGS: [u64; 2] = [0x0000000000000008, 0x0000000000000001];
pub const UNCASTLE_WHITE_QUEENSIDE_FLAGS: [u64; 2] = [0x000000000000008, 0x0000000000000080];
pub const UNCASTLE_BLACK_KINGSIDE_FLAGS: [u64; 2] = [0x0800000000000000, 0x0100000000000000];
pub const UNCASTLE_BLACK_QUEENSIDE_FLAGS: [u64; 2] =[0x0800000000000000, 0x8000000000000000];

pub const WHITE_KINGSIDE_CASTLING_FLAG: u8 = 0x08;
pub const WHITE_QUEENSIDE_CASTLING_FLAG: u8 = 0x04;
pub const BLACK_KINGSIDE_CASTLING_FLAG: u8 = 0x02;
pub const BLACK_QUEENSIDE_CASTLING_FLAG: u8 = 0x01;
pub const NULL_SQUARE: u8 = 64;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Board {
    pub main_bitboard: u64,
    pub empty_bitboard: u64,
    pub colour_bitboards: [u64; 2], // W B
    pub piece_bitboards: [u64; 12], // white and black separately, kpqrbn wb
    pub active_player: Colour,
    pub inactive_player: Colour,
    pub castling_rights: u8, // The bits are boolean and stand for: White: KQ, Black: kq
    pub en_passant_possibility: u8, // Tile, where en passant can be made. 64 if no such tile exists

    // The halfmove clock specifies a decimal number of half moves with respect to the 50 move draw rule.
    // It is reset to zero after a capture or a pawn move and incremented otherwise.
    pub half_moves: u8,
    pub plies: u32,
    pub zobrist: u64,
    pub piece_counter: [u8; 12]
}

impl Board {
    pub fn new() -> Self {
        Board {
            main_bitboard: 0,
            empty_bitboard: u64::MAX,
            colour_bitboards: [0; 2],
            piece_bitboards: [0; 12],
            active_player: WHITE,
            inactive_player: BLACK,
            castling_rights: 0,
            en_passant_possibility: 64,
            half_moves: 0,
            plies: 0,
            zobrist: 0,
            piece_counter: [0;12]
        }
    }

    pub fn from_fen(fen: &str) -> Self {
        let mut board = Board {
            main_bitboard: 0,
            empty_bitboard: u64::MAX,
            colour_bitboards: [0; 2],
            piece_bitboards: [0; 12],
            active_player: WHITE,
            inactive_player: BLACK,
            castling_rights: 0,
            en_passant_possibility: 64,
            half_moves: 0,
            plies: 0,
            zobrist: 0,
            piece_counter: [0; 12]
        };

        board.read_fen(fen);
        board
    }

    /// Register a piece on corresponding bitboards, given information about the desired piece
    /// Parameters:
    ///     - piece - piece type
    ///     - colour - piece colour
    ///     - tile - tile number (u32)
    pub fn put_piece(&mut self, piece: Piece, colour: Colour, tile: u32) {
        let bit = 1u64 << tile;
        self.main_bitboard |= bit;
        self.empty_bitboard ^= bit;
        self.colour_bitboards[colour as usize] |= bit;
        let index = piece as usize + 6 * colour as usize;
        self.piece_bitboards[index] |= bit;
        self.zobrist ^= ZOBRIST_TABLE.pieces[index][tile as usize];
        self.piece_counter[index] += 1;
    }

    /// Switches active player to inactive and inactive one to active
    pub fn switch_active_player(&mut self) {
        let temp = self.active_player;
        self.active_player = self.inactive_player;
        self.inactive_player = temp;

        self.zobrist ^= ZOBRIST_TABLE.active_player;
    }

    /// Calculates Manhattan distance between two given squares
    /// The squares are given as their number in the order (not bit)
    /// NOTE: corners are NOT treated as connections
    pub fn manhattan_distance(square1: u8, square2: u8) -> u8 {
        let file1 = square1 % 8;
        let rank1 = square1 / 8;

        let file2 = square2 % 8;
        let rank2 = square2 / 8;

        u8::abs_diff(file1, file2) + u8::abs_diff(rank1, rank2)
    }

    /// Calculates Chebyshev distance between two given squares
    /// The squares are given as their number in the order (not bit)
    /// NOTE: Chebyshev distance treats corners as rightful connections
    pub fn chebyshev_distance(square1: u8, square2: u8) -> u8 {
        let file1 = square1 % 8;
        let rank1 = square1 / 8;

        let file2 = square2 % 8;
        let rank2 = square2 / 8;

        max(u8::abs_diff(file1, file2), u8::abs_diff(rank1, rank2))
    }

    /// Read in the FEN (Forsyth-Edwards Notation) and adjust the board's attributes accordingly
    /// parameters:
    ///     board - Board object we are considering
    ///     fen - FEN string holding board position
    pub fn read_fen(&mut self, fen: &str) {
        let board = Board::new();
        *self = board;

        let fen = if fen == "" { START_POSITION } else { fen };
        // println!("Received fen: {}", fen);

        let mut scanner = ScannerStr::new(fen);

        let pieces = scanner.next().unwrap_or_default().unwrap_or_default().split('/');

        let mut tile = 63;
        for rank in pieces {
            for mut char in rank.chars() {
                let colour = if char.is_lowercase() { BLACK } else { WHITE };
                char.make_ascii_lowercase();
                match char {
                    'k' => self.put_piece(Piece::KING, colour, tile),
                    'p' => self.put_piece(Piece::PAWN, colour, tile),
                    'q' => self.put_piece(Piece::QUEEN, colour, tile),
                    'r' => self.put_piece(Piece::ROOK, colour, tile),
                    'b' => self.put_piece(Piece::BISHOP, colour, tile),
                    'n' => self.put_piece(Piece::KNIGHT, colour, tile),
                    _ => {
                        if char.is_ascii_digit() {
                            let digit = char.to_digit(10).unwrap_or_default();
                            tile -= digit - 1
                        }
                    }
                }

                if tile > 0 {
                    tile -= 1;
                }
            }
        }

        let player = scanner.next().unwrap_or_default().unwrap_or_default();
        if player == "b" {
            self.active_player = BLACK;
            self.inactive_player = WHITE;
        } else {
            self.active_player = WHITE;
            self.inactive_player = BLACK;
        }

        let castling = scanner.next().unwrap_or_default().unwrap_or_default();
        self.castling_rights = 0;
        for char in castling.chars() {
            match char {
                'K' => self.castling_rights |= WHITE_KINGSIDE_CASTLING_FLAG,
                'Q' => self.castling_rights |= WHITE_QUEENSIDE_CASTLING_FLAG,
                'k' => self.castling_rights |= BLACK_KINGSIDE_CASTLING_FLAG,
                'q' => self.castling_rights |= BLACK_QUEENSIDE_CASTLING_FLAG,
                _ => { break; }
            }
        }

        let en_passant = scanner.next().unwrap_or_default().unwrap_or_default();
        if en_passant == "-" {
            self.en_passant_possibility = 64;
        } else {
            let mut chars = en_passant.chars();
            let file = 'h' as u32 - chars.next().unwrap_or_default() as u32;
            let rank = chars.next().unwrap_or_default().to_digit(10).unwrap_or_default() - 1;
            let tile = file + rank * 8;
            self.en_passant_possibility = tile as u8;
        }

        let half_moves = scanner.next().unwrap_or_default().unwrap_or_default().parse().unwrap_or_default();
        self.half_moves = half_moves;

        let full_moves: u32 = scanner.next().unwrap_or_default().unwrap_or_default().parse().unwrap_or_default();

        // Ply counter is even if white is to move, odd if black is to move.
        // plies = 0 before the start of the game, and 1 after the first move, and so on.
        self.plies = {if full_moves == 0 {0} else {full_moves - 1}} * 2 + { if self.active_player == BLACK { 1 } else { 0 } };

        self.zobrist = zobrist_hash(&self);

        // self.print_board();
    }

    /// Given a u8 square representation, outputs a human-readable format of the square name.
    /// E.g.: 14 -> b2
    pub fn decode_square(square: u8) -> String {
        let mut algebraic = String::new();

        algebraic.push(char::from_u32('h' as u32 - square as u32 % 8).unwrap_or_default());
        algebraic.push(char::from_digit(square as u32 / 8 + 1, 10).unwrap_or_default());

        algebraic
    }

    /// Given a human-readable format of the square name, outputs a u8 square representation.
    /// E.g.: b2 -> 14
    pub fn encode_square(file: &char, rank: &char) -> u8 {
        let square_file = 'h' as u8 - *file as u8;
        let square_rank = rank.to_digit(10).unwrap_or_default() as u8 - 1;

        square_file + square_rank * 8
    }

    /// Checks if the given square is empty on the given board.
    pub fn is_square_empty(&self, square: u8) -> bool {
        self.main_bitboard & (1u64 << square) == 0
    }

    /// Outputs the piece occupying the given square.
    /// Returns an option of a Piece enum.
    /// If the square is empty, it returns None.
    pub fn get_piece_from_square(&self, square: u8) -> Option<Piece> {
        let tile = 1u64 << square;
        for index in 0..12 {
            if self.piece_bitboards[index] & tile != 0 {
                return Option::from(FromPrimitive::from_usize(index % 6));
            }
        }

        None
    }

    /// Outputs the piece occupying the given square if it belongs to a given player.
    /// Returns an option of a Piece enum.
    /// If the square is empty or occupied by a piece of the other player, it returns None.
    pub fn get_piece_from_square_by_player(&self, square: u8, player: usize) -> Option<Piece> {
        let tile = 1u64 << square;
        for index in 6* player..6* player + 6 {
            if self.piece_bitboards[index] & tile != 0 {
                return Option::from(FromPrimitive::from_usize(index % 6));
            }
        }

        None
    }

    /// Outputs whether pawns and kings are the only pieces left in the game.
    pub fn is_pawn_and_king_endgame(&self) -> bool {
        for piece in 2..6 {
            if self.piece_counter[piece] != 0 { return false; }
            if self.piece_counter[piece + 6] != 0 { return false; }
        }

        return true;
    }
}

#[cfg(test)]
mod tests {
    use crate::piece::Piece::{BISHOP, KING, KNIGHT, PAWN, QUEEN, ROOK};
    use super::*;

    #[test]
    fn start_position() {
        let mut board = Board::new();
        let fen = "rnbqkbnr/pppppppp/8/8/8/8/PPPPPPPP/RNBQKBNR w KQkq - 0 1";
        assert_eq!(fen, START_POSITION);
        board.read_fen(fen);
        assert_eq!(board.main_bitboard, 0b1111111111111111000000000000000000000000000000001111111111111111);
        assert_eq!(board.empty_bitboard, u64::MAX - board.main_bitboard);
        assert_eq!(board.colour_bitboards[0], 0b0000000000000000000000000000000000000000000000001111111111111111);
        assert_eq!(board.colour_bitboards[1], 0b1111111111111111000000000000000000000000000000000000000000000000);
        assert_eq!(board.piece_bitboards[0], 0b0000000000000000000000000000000000000000000000000000000000001000);
        assert_eq!(board.piece_bitboards[1], 0b0000000000000000000000000000000000000000000000001111111100000000);
        assert_eq!(board.piece_bitboards[2], 0b0000000000000000000000000000000000000000000000000000000000010000);
        assert_eq!(board.piece_bitboards[3], 0b0000000000000000000000000000000000000000000000000000000010000001);
        assert_eq!(board.piece_bitboards[4], 0b0000000000000000000000000000000000000000000000000000000000100100);
        assert_eq!(board.piece_bitboards[5], 0b0000000000000000000000000000000000000000000000000000000001000010);
        assert_eq!(board.piece_bitboards[6], 0b0000100000000000000000000000000000000000000000000000000000000000);
        assert_eq!(board.piece_bitboards[7], 0b0000000011111111000000000000000000000000000000000000000000000000);
        assert_eq!(board.piece_bitboards[8], 0b0001000000000000000000000000000000000000000000000000000000000000);
        assert_eq!(board.piece_bitboards[9], 0b1000000100000000000000000000000000000000000000000000000000000000);
        assert_eq!(board.piece_bitboards[10], 0b0010010000000000000000000000000000000000000000000000000000000000);
        assert_eq!(board.piece_bitboards[11], 0b0100001000000000000000000000000000000000000000000000000000000000);
        assert_eq!(board.active_player, WHITE);
        assert_eq!(board.inactive_player, BLACK);
        assert_eq!(board.castling_rights, 15);
        assert_eq!(board.en_passant_possibility, 64);
        assert_eq!(board.half_moves, 0);
        assert_eq!(board.plies, 0);
        assert_eq!(board.zobrist, zobrist_hash(&board));
        assert_eq!(board.piece_counter[0], 1);
        assert_eq!(board.piece_counter[1], 8);
        assert_eq!(board.piece_counter[2], 1);
        assert_eq!(board.piece_counter[3], 2);
        assert_eq!(board.piece_counter[4], 2);
        assert_eq!(board.piece_counter[5], 2);
        assert_eq!(board.piece_counter[6], 1);
        assert_eq!(board.piece_counter[7], 8);
        assert_eq!(board.piece_counter[8], 1);
        assert_eq!(board.piece_counter[9], 2);
        assert_eq!(board.piece_counter[10], 2);
        assert_eq!(board.piece_counter[11], 2);
    }

    #[test]
    fn no_castling() {
        let mut board = Board::new();
        let fen = "rnbqkbnr/pppppppp/8/8/8/8/PPPPPPPP/RNBQKBNR w - - 0 1";
        board.read_fen(fen);

        assert_eq!(board.castling_rights, 0);
    }

    #[test]
    fn qw_kb_castling() {
        let mut board = Board::new();
        let fen = "rnbqkbnr/pppppppp/8/8/8/8/PPPPPPPP/RNBQKBNR w Qk - 0 1";
        board.read_fen(fen);

        assert_eq!(board.castling_rights, 6);
    }

    #[test]
    fn check_en_passant() {
        let mut board = Board::new();
        let fen = "rnbqkbnr/pppppppp/8/8/8/8/PPPPPPPP/RNBQKBNR w - f2 0 1";
        board.read_fen(fen);

        assert_eq!(board.en_passant_possibility, 10);
    }

    #[test]
    fn position_2() {
        let mut board = Board::new();
        let fen = "rnbqkbnr/pppppppp/8/8/4P3/8/PPPP1PPP/RNBQKBNR b KQkq e3 0 1";
        board.read_fen(fen);
        assert_eq!(board.main_bitboard,       0b1111111111111111000000000000000000001000000000001111011111111111);
        assert_eq!(board.empty_bitboard, u64::MAX - board.main_bitboard);
        assert_eq!(board.colour_bitboards[0], 0b0000000000000000000000000000000000001000000000001111011111111111);
        assert_eq!(board.colour_bitboards[1], 0b1111111111111111000000000000000000000000000000000000000000000000);
        assert_eq!(board.piece_bitboards[0], 0b0000000000000000000000000000000000000000000000000000000000001000);
        assert_eq!(board.piece_bitboards[1],  0b0000000000000000000000000000000000001000000000001111011100000000);
        assert_eq!(board.piece_bitboards[2], 0b0000000000000000000000000000000000000000000000000000000000010000);
        assert_eq!(board.piece_bitboards[3], 0b0000000000000000000000000000000000000000000000000000000010000001);
        assert_eq!(board.piece_bitboards[4], 0b0000000000000000000000000000000000000000000000000000000000100100);
        assert_eq!(board.piece_bitboards[5], 0b0000000000000000000000000000000000000000000000000000000001000010);
        assert_eq!(board.piece_bitboards[6], 0b0000100000000000000000000000000000000000000000000000000000000000);
        assert_eq!(board.piece_bitboards[7], 0b0000000011111111000000000000000000000000000000000000000000000000);
        assert_eq!(board.piece_bitboards[8], 0b0001000000000000000000000000000000000000000000000000000000000000);
        assert_eq!(board.piece_bitboards[9], 0b1000000100000000000000000000000000000000000000000000000000000000);
        assert_eq!(board.piece_bitboards[10], 0b0010010000000000000000000000000000000000000000000000000000000000);
        assert_eq!(board.piece_bitboards[11], 0b0100001000000000000000000000000000000000000000000000000000000000);
        assert_eq!(board.active_player, BLACK);
        assert_eq!(board.inactive_player, WHITE);
        assert_eq!(board.castling_rights, 15);
        assert_eq!(board.en_passant_possibility, 19);
        assert_eq!(board.half_moves, 0);
        assert_eq!(board.plies, 1);
        assert_eq!(board.zobrist, zobrist_hash(&board));
        assert_eq!(board.piece_counter[0], 1);
        assert_eq!(board.piece_counter[1], 8);
        assert_eq!(board.piece_counter[2], 1);
        assert_eq!(board.piece_counter[3], 2);
        assert_eq!(board.piece_counter[4], 2);
        assert_eq!(board.piece_counter[5], 2);
        assert_eq!(board.piece_counter[6], 1);
        assert_eq!(board.piece_counter[7], 8);
        assert_eq!(board.piece_counter[8], 1);
        assert_eq!(board.piece_counter[9], 2);
        assert_eq!(board.piece_counter[10], 2);
        assert_eq!(board.piece_counter[11], 2);
    }

    #[test]
    fn position_3() {
        let mut board = Board::new();
        let fen = "rnbqkbnr/pp1ppppp/8/2p5/4P3/5N2/PPPP1PPP/RNBQKB1R b K - 1 2";
        board.read_fen(fen);
        assert_eq!(board.main_bitboard,       0b1111111111011111000000000010000000001000000001001111011111111101);
        assert_eq!(board.empty_bitboard, u64::MAX - board.main_bitboard);
        assert_eq!(board.colour_bitboards[0], 0b0000000000000000000000000000000000001000000001001111011111111101);
        assert_eq!(board.colour_bitboards[1], 0b1111111111011111000000000010000000000000000000000000000000000000);
        assert_eq!(board.piece_bitboards[0],  0b0000000000000000000000000000000000000000000000000000000000001000);
        assert_eq!(board.piece_bitboards[1],  0b0000000000000000000000000000000000001000000000001111011100000000);
        assert_eq!(board.piece_bitboards[2],  0b0000000000000000000000000000000000000000000000000000000000010000);
        assert_eq!(board.piece_bitboards[3],  0b0000000000000000000000000000000000000000000000000000000010000001);
        assert_eq!(board.piece_bitboards[4],  0b0000000000000000000000000000000000000000000000000000000000100100);
        assert_eq!(board.piece_bitboards[5],  0b0000000000000000000000000000000000000000000001000000000001000000);
        assert_eq!(board.piece_bitboards[6],  0b0000100000000000000000000000000000000000000000000000000000000000);
        assert_eq!(board.piece_bitboards[7],  0b0000000011011111000000000010000000000000000000000000000000000000);
        assert_eq!(board.piece_bitboards[8],  0b0001000000000000000000000000000000000000000000000000000000000000);
        assert_eq!(board.piece_bitboards[9],  0b1000000100000000000000000000000000000000000000000000000000000000);
        assert_eq!(board.piece_bitboards[10], 0b0010010000000000000000000000000000000000000000000000000000000000);
        assert_eq!(board.piece_bitboards[11], 0b0100001000000000000000000000000000000000000000000000000000000000);
        assert_eq!(board.active_player, BLACK);
        assert_eq!(board.inactive_player, WHITE);
        assert_eq!(board.castling_rights, 8);
        assert_eq!(board.en_passant_possibility, 64);
        assert_eq!(board.half_moves, 1);
        assert_eq!(board.plies, 3);
        assert_eq!(board.zobrist, zobrist_hash(&board));
        assert_eq!(board.piece_counter[0], 1);
        assert_eq!(board.piece_counter[1], 8);
        assert_eq!(board.piece_counter[2], 1);
        assert_eq!(board.piece_counter[3], 2);
        assert_eq!(board.piece_counter[4], 2);
        assert_eq!(board.piece_counter[5], 2);
        assert_eq!(board.piece_counter[6], 1);
        assert_eq!(board.piece_counter[7], 8);
        assert_eq!(board.piece_counter[8], 1);
        assert_eq!(board.piece_counter[9], 2);
        assert_eq!(board.piece_counter[10], 2);
        assert_eq!(board.piece_counter[11], 2);
    }

    #[test]
    fn decode_square() {
        assert_eq!("b2", Board::decode_square(14));
    }

    #[test]
    fn check_distance() {
        assert_eq!(0, Board::manhattan_distance(0, 0));
        assert_eq!(1, Board::manhattan_distance(0, 1));
        assert_eq!(1, Board::manhattan_distance(0, 8));
        assert_eq!(2, Board::manhattan_distance(0, 9));
        assert_eq!(3, Board::manhattan_distance(0, 10));
        assert_eq!(7, Board::manhattan_distance(0, 56));
        assert_eq!(14, Board::manhattan_distance(0, 63));
    }

    #[test]
    fn check_chebyshev_distance() {
        assert_eq!(1, Board::chebyshev_distance(0,8));
        assert_eq!(1, Board::chebyshev_distance(0,9));
        assert_eq!(0, Board::chebyshev_distance(0,0));
        assert_eq!(1, Board::chebyshev_distance(0,1));
        assert_eq!(2, Board::chebyshev_distance(0,10));
        assert_eq!(7, Board::chebyshev_distance(0, 56));
        assert_eq!(7, Board::chebyshev_distance(0, 63));
    }

    #[test]
    fn check_get_piece_from_square() {
        let mut board = Board::new();
        board.read_fen(START_POSITION);

        assert_eq!(Option::from(PAWN), board.get_piece_from_square(8));
        assert_eq!(Option::from(PAWN), board.get_piece_from_square(13));
        assert_eq!(Option::from(PAWN), board.get_piece_from_square(49));
        assert_eq!(Option::from(ROOK), board.get_piece_from_square(0));
        assert_eq!(Option::from(ROOK), board.get_piece_from_square(63));
        assert_eq!(Option::from(KNIGHT), board.get_piece_from_square(6));
        assert_eq!(Option::from(KNIGHT), board.get_piece_from_square(57));
        assert_eq!(Option::from(BISHOP), board.get_piece_from_square(2));
        assert_eq!(Option::from(BISHOP), board.get_piece_from_square(58));
        assert_eq!(Option::from(QUEEN), board.get_piece_from_square(4));
        assert_eq!(Option::from(QUEEN), board.get_piece_from_square(60));
        assert_eq!(Option::from(KING), board.get_piece_from_square(3));
        assert_eq!(Option::from(KING), board.get_piece_from_square(59));
        assert_eq!(None, board.get_piece_from_square(30));
    }

    #[test]
    fn check_get_piece_from_square_by_player() {
        let mut board = Board::new();
        board.read_fen(START_POSITION);

        assert_eq!(Option::from(PAWN), board.get_piece_from_square_by_player(8, 0));
        assert_eq!(None, board.get_piece_from_square_by_player(13, 1));
        assert_eq!(None, board.get_piece_from_square_by_player(49, 0));
        assert_eq!(None, board.get_piece_from_square_by_player(0, 1));
        assert_eq!(Option::from(ROOK), board.get_piece_from_square_by_player(63, 1));
        assert_eq!(Option::from(KNIGHT), board.get_piece_from_square_by_player(6, 0));
        assert_eq!(Option::from(KNIGHT), board.get_piece_from_square_by_player(57, 1));
        assert_eq!(None, board.get_piece_from_square_by_player(2, 1));
        assert_eq!(Option::from(BISHOP), board.get_piece_from_square_by_player(58, 1));
        assert_eq!(Option::from(QUEEN), board.get_piece_from_square_by_player(4, 0));
        assert_eq!(None, board.get_piece_from_square_by_player(60, 0));
        assert_eq!(Option::from(KING), board.get_piece_from_square_by_player(3, 0));
        assert_eq!(Option::from(KING), board.get_piece_from_square_by_player(59, 1));
        assert_eq!(None, board.get_piece_from_square_by_player(30, 0));
    }

    #[test]
    fn check_read_fen_resets_board_state() {
        let mut board = Board::new();

        let fen = "rnbqkbnr/pp1ppppp/8/2p5/4P3/5N2/PPPP1PPP/RNBQKB1R b K - 1 2";
        board.read_fen(fen);

        let fen = "rnbqkbnr/pppppppp/8/8/4P3/8/PPPP1PPP/RNBQKBNR b KQkq e3 0 1";
        board.read_fen(fen);
        assert_eq!(board.main_bitboard,       0b1111111111111111000000000000000000001000000000001111011111111111);
        assert_eq!(board.empty_bitboard, u64::MAX - board.main_bitboard);
        assert_eq!(board.colour_bitboards[0], 0b0000000000000000000000000000000000001000000000001111011111111111);
        assert_eq!(board.colour_bitboards[1], 0b1111111111111111000000000000000000000000000000000000000000000000);
        assert_eq!(board.piece_bitboards[0], 0b0000000000000000000000000000000000000000000000000000000000001000);
        assert_eq!(board.piece_bitboards[1],  0b0000000000000000000000000000000000001000000000001111011100000000);
        assert_eq!(board.piece_bitboards[2], 0b0000000000000000000000000000000000000000000000000000000000010000);
        assert_eq!(board.piece_bitboards[3], 0b0000000000000000000000000000000000000000000000000000000010000001);
        assert_eq!(board.piece_bitboards[4], 0b0000000000000000000000000000000000000000000000000000000000100100);
        assert_eq!(board.piece_bitboards[5], 0b0000000000000000000000000000000000000000000000000000000001000010);
        assert_eq!(board.piece_bitboards[6], 0b0000100000000000000000000000000000000000000000000000000000000000);
        assert_eq!(board.piece_bitboards[7], 0b0000000011111111000000000000000000000000000000000000000000000000);
        assert_eq!(board.piece_bitboards[8], 0b0001000000000000000000000000000000000000000000000000000000000000);
        assert_eq!(board.piece_bitboards[9], 0b1000000100000000000000000000000000000000000000000000000000000000);
        assert_eq!(board.piece_bitboards[10], 0b0010010000000000000000000000000000000000000000000000000000000000);
        assert_eq!(board.piece_bitboards[11], 0b0100001000000000000000000000000000000000000000000000000000000000);
        assert_eq!(board.active_player, BLACK);
        assert_eq!(board.inactive_player, WHITE);
        assert_eq!(board.castling_rights, 15);
        assert_eq!(board.en_passant_possibility, 19);
        assert_eq!(board.half_moves, 0);
        assert_eq!(board.plies, 1);
        assert_eq!(board.zobrist, zobrist_hash(&board));
        assert_eq!(board.piece_counter[0], 1);
        assert_eq!(board.piece_counter[1], 8);
        assert_eq!(board.piece_counter[2], 1);
        assert_eq!(board.piece_counter[3], 2);
        assert_eq!(board.piece_counter[4], 2);
        assert_eq!(board.piece_counter[5], 2);
        assert_eq!(board.piece_counter[6], 1);
        assert_eq!(board.piece_counter[7], 8);
        assert_eq!(board.piece_counter[8], 1);
        assert_eq!(board.piece_counter[9], 2);
        assert_eq!(board.piece_counter[10], 2);
        assert_eq!(board.piece_counter[11], 2);
    }

    #[test]
    fn check_tile_is_empty() {
        let board = Board::from_fen(START_POSITION);
        assert!(board.is_square_empty(16));
        assert!(!board.is_square_empty(15));
        assert!(!board.is_square_empty(0));
        assert!(board.is_square_empty(31));
        assert!(!board.is_square_empty(48));
        assert!(board.is_square_empty(47));
        assert!(!board.is_square_empty(63));
        assert!(!board.is_square_empty(3));
        assert!(!board.is_square_empty(60));
    }
}