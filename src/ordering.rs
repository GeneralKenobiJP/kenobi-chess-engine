//! Move ordering before the search tree traversal.
//! Implements move ordering heuristics to sort the moves
//! in such way that the likely best moves are evaluated as soon as possible,
//! to maximize the number of branches prunned in the alpha-beta prunning,
//! thus making the search algorithm faster
//!
//! The MovePicker hands out the moves of a node on demand, one stage at a time:
//! 1. Hash moves - the (up to three) best moves stored in the transposition table for the position
//! 2. Captures - ordered by MVV-LVA (most valuable victim, least valuable aggressor),
//!    with a recapture on the square of the last capture first
//! 3. Killer moves - moves that caused a beta cutoff in another node at the same ply
//! 4. All the remaining moves, in the order they were generated
//! A stage is only computed once all the moves of the previous stages have been handed out,
//! so e.g. a cutoff caused by a hash move saves the work of ordering the captures.
//!
//! The MovePicker keeps a separate state for each search ply,
//! so that the recursive search does not overwrite the state of its parent nodes.
//! It does not hold any references - the data it needs from the search
//! (moves, hash moves, the board) is either copied in or passed as an argument.

use std::cmp::Reverse;
use std::collections::VecDeque;
use num_derive::{FromPrimitive, ToPrimitive};
use num_traits::{FromPrimitive, ToPrimitive};
use crate::board::{Board, NULL_SQUARE};
use crate::move_generator::{Move, CAPTURE_SQUARE_MASK, MAX_MOVES_IN_POSITION, NO_CAPTURE};

/// Maximum number of plies the ordering state is kept for
/// (one pair of killer moves and one node state per ply).
pub const MAX_PLY: usize = 1024;

// Both arrays are indexed by Piece (KING, PAWN, QUEEN, ROOK, BISHOP, KNIGHT).
// The higher the priority, the earlier the capture is handed out.
const AGGRESSOR_PRIORITY: [i32; 6] = [0, 5, 1, 2, 3, 4];
const VICTIM_PRIORITY: [i32; 6] = [600, 100, 500, 400, 300, 290];

/// Stage of the move picker. The stages are processed in the order of their indices,
/// starting from index 0 and advancing the index by one.
/// To add a stage, insert it at the desired index (shifting the following ones)
/// and handle it in MovePicker::next_move(). Done must remain the last stage.
#[derive(Clone, Copy, Debug, Eq, PartialEq, FromPrimitive, ToPrimitive)]
enum Stage {
    HashMoves = 0,
    Captures = 1,
    KillerMoves = 2,
    Remaining = 3,
    Done = 4,
}

impl Stage {
    /// The stage at index 0.
    fn first() -> Self {
        FromPrimitive::from_u8(0).unwrap()
    }

    /// The stage at the next index. Done is followed by Done.
    fn next(self) -> Self {
        ToPrimitive::to_u8(&self)
            .and_then(|index| FromPrimitive::from_u8(index + 1))
            .unwrap_or(Stage::Done)
    }
}

/// Ordering state of a single node of the search tree.
#[derive(Debug, Eq, PartialEq)]
struct NodeState {
    stage: Stage,
    remaining: Vec<Move>, // moves that have not been queued yet
    queue: VecDeque<Move>, // moves of the current stage, in the order they will be handed out
    hash_moves: [Option<Move>; 3],
    recapture_square: u8, // NULL_SQUARE if the move leading to this node was not a capture
}

/// Hands out the moves of the nodes of the search tree in a heuristic order.
/// Owns the killer moves, which are shared by all the nodes at the same ply.
#[derive(Debug, Eq, PartialEq)]
pub struct MovePicker {
    killer_moves: [[Option<Move>; 2]; MAX_PLY],
    nodes: Vec<NodeState>, // one per ply
}

impl MovePicker {
    pub fn new() -> Self {
        Self {
            killer_moves: [[None; 2]; MAX_PLY],
            nodes: (0..MAX_PLY).map(|_| NodeState::new()).collect(),
        }
    }

    /// Clears the killer moves and the state of all the nodes,
    /// leaving the move picker exactly as constructed by new().
    /// Should be called before a new game.
    pub fn clear(&mut self) {
        *self = Self::new();
    }

    /// Prepares the node at the given ply for handing out its moves.
    /// Must be called before the first next_move() call for the node.
    /// * ply - search ply of the node (distance from the root), must be lower than MAX_PLY
    /// * moves - (pseudo-legal) moves generated for the node; they are copied
    /// * hash_moves - best moves stored in the transposition table for the node's position.
    ///     Moves absent from `moves` are ignored, so an entry of a colliding position is harmless.
    /// * last_capture - top of the move list's capture history (MoveList::get_last_capture())
    /// * allowed_moves - if supplied, only these moves are handed out (UCI `searchmoves` at the root)
    pub fn init_node(
        &mut self,
        ply: usize,
        moves: &[Move],
        hash_moves: [Option<Move>; 3],
        last_capture: Option<u16>,
        allowed_moves: Option<&[Move]>,
    ) {
        let recapture_square = Self::recapture_square(last_capture);
        self.nodes[ply].reset(moves, hash_moves, recapture_square, allowed_moves);
    }

    /// Hands out the next move of the node at the given ply, or None if all its moves have been handed out.
    /// Every move supplied to init_node() is handed out exactly once.
    /// * ply - search ply of the node, the same as supplied to init_node()
    /// * board - the node's position; it must be the same position as when init_node() was called
    ///     (so every move made in between must have been unmade)
    pub fn next_move(&mut self, ply: usize, board: &Board) -> Option<Move> {
        let killer_moves = self.killer_moves[ply];
        let node = &mut self.nodes[ply];

        loop {
            if let Some(piece_move) = node.queue.pop_front() {
                return Some(piece_move);
            }

            // The queue is empty - queue up the moves of the current stage and advance to the next one.
            match node.stage {
                Stage::HashMoves => node.queue_hash_moves(),
                Stage::Captures => node.queue_captures(board),
                Stage::KillerMoves => node.queue_killer_moves(killer_moves),
                Stage::Remaining => node.queue_remaining(),
                Stage::Done => return None,
            }
            node.stage = node.stage.next();
        }
    }

    /// Stores a killer move at the given ply.
    /// Killer moves are moves that caused a beta cutoff - since the positions at the same ply
    /// are often similar, such a move is likely to cause a cutoff in a sibling node as well.
    /// Two killer moves are kept per ply: the new move is stored at index 0,
    /// and the previous move at index 0 moves to index 1 (unless it is the same move).
    /// * ply - search ply of the node, where the cutoff occurred
    /// * killer_move - the move that caused the cutoff
    pub fn store_killer(&mut self, ply: usize, killer_move: Move) {
        let killer_moves = &mut self.killer_moves[ply];
        if killer_moves[0] != Some(killer_move) {
            killer_moves[1] = killer_moves[0];
            killer_moves[0] = Some(killer_move);
        }
    }

    /// Retrieves the killer moves stored at the given ply (the most recent one at index 0).
    pub fn get_killer_moves(&self, ply: usize) -> [Option<Move>; 2] {
        self.killer_moves[ply]
    }

    /// Decodes the square of the last capture from the top of the capture history.
    /// Returns NULL_SQUARE if there was no capture.
    fn recapture_square(last_capture: Option<u16>) -> u8 {
        match last_capture {
            Some(capture) if capture != NO_CAPTURE => ((capture & CAPTURE_SQUARE_MASK) >> 8) as u8,
            _ => NULL_SQUARE,
        }
    }
}

impl NodeState {
    fn new() -> Self {
        Self {
            stage: Stage::Done,
            remaining: Vec::with_capacity(MAX_MOVES_IN_POSITION),
            queue: VecDeque::with_capacity(MAX_MOVES_IN_POSITION),
            hash_moves: [None; 3],
            recapture_square: NULL_SQUARE,
        }
    }

    /// Resets the node state for handing out the given moves (refer to MovePicker::init_node()).
    fn reset(&mut self, moves: &[Move], hash_moves: [Option<Move>; 3], recapture_square: u8,
             allowed_moves: Option<&[Move]>) {
        self.stage = Stage::first();
        self.queue.clear();
        self.remaining.clear();
        match allowed_moves {
            Some(allowed) => self.remaining.extend(
                moves.iter().copied().filter(|piece_move| allowed.contains(piece_move))),
            None => self.remaining.extend_from_slice(moves),
        }
        self.hash_moves = hash_moves;
        self.recapture_square = recapture_square;
    }

    /// Moves the given move from the remaining moves to the end of the queue.
    /// Does nothing if the move is not among the remaining moves
    /// (it was not generated for this node, or it has already been queued).
    fn queue_move(&mut self, piece_move: Move) {
        if let Some(index) = self.remaining.iter().position(|remaining| *remaining == piece_move) {
            self.queue.push_back(self.remaining.remove(index));
        }
    }

    /// Queues the hash moves, best first.
    fn queue_hash_moves(&mut self) {
        for piece_move in self.hash_moves.into_iter().flatten() {
            self.queue_move(piece_move);
        }
    }

    /// Queues the remaining captures, ordered by MVV-LVA,
    /// with captures on the recapture square first.
    /// En passant is not a capture here, as its target square is empty.
    /// Must be called with an empty queue.
    fn queue_captures(&mut self, board: &Board) {
        debug_assert!(self.queue.is_empty());
        let recapture_square = self.recapture_square;

        self.queue.extend(
            self.remaining.extract_if(.., |piece_move| !board.is_square_empty(piece_move.target)));

        self.queue.make_contiguous().sort_unstable_by_key(|piece_move| {
            let victim_priority = board
                .get_piece_from_square(piece_move.target)
                .map_or(0, |victim| VICTIM_PRIORITY[victim as usize]);

            (
                piece_move.target != recapture_square,
                Reverse(victim_priority),
                Reverse(AGGRESSOR_PRIORITY[piece_move.piece as usize]),
            )
        });
    }

    /// Queues the killer moves that are among the remaining moves, the most recent one first.
    fn queue_killer_moves(&mut self, killer_moves: [Option<Move>; 2]) {
        for piece_move in killer_moves.into_iter().flatten() {
            self.queue_move(piece_move);
        }
    }

    /// Queues all the remaining moves, in the order they were generated.
    fn queue_remaining(&mut self) {
        self.queue.extend(self.remaining.drain(..));
    }
}

#[cfg(test)]
mod tests {
    use crate::board::START_POSITION;
    use crate::move_generator::MoveList;
    use crate::piece::Piece::{BISHOP, KNIGHT, PAWN, QUEEN, ROOK};
    use super::*;

    const TEST_PLY: usize = 1;
    // White to move, captures: exf5, Nxf5 (knight victim), exd5, Bxd5, Qxd4 (pawn victims)
    const MVV_LVA_POSITION: &str = "r1bqkbnr/ppp2ppp/8/3p1n2/2BpP3/6N1/PPP2PPP/RNBQK2R w KQkq - 0 1";
    // Black to move, e5xd4 leads to MVV_LVA_POSITION, where Qxd4 is a recapture
    const RECAPTURE_POSITION: &str = "r1bqkbnr/ppp2ppp/8/3ppn2/2BPP3/6N1/PPP2PPP/RNBQK2R b KQkq - 0 1";

    /// Hands out all the moves of the node at the given ply,
    /// making and unmaking each of them in between, as the search does.
    fn pick_all(move_picker: &mut MovePicker, move_list: &mut MoveList, ply: usize) -> Vec<Move> {
        let mut picked = Vec::new();
        while let Some(piece_move) = move_picker.next_move(ply, move_list.get_board()) {
            move_list.make_move(&piece_move);
            move_list.unmake_move(&piece_move);
            picked.push(piece_move);
        }
        picked
    }

    /// Asserts that every generated move has been handed out exactly once.
    fn assert_each_move_once(generated: &[Move], picked: &[Move]) {
        assert_eq!(generated.len(), picked.len());
        for piece_move in generated {
            assert_eq!(1, picked.iter().filter(|picked_move| *picked_move == piece_move).count(),
                       "{:?} not handed out exactly once", piece_move);
        }
    }

    #[test]
    fn check_stage_order() {
        let mut stage = Stage::first();
        let mut stages = vec![stage];
        while stage != Stage::Done {
            stage = stage.next();
            stages.push(stage);
        }

        assert_eq!(vec![Stage::HashMoves, Stage::Captures, Stage::KillerMoves, Stage::Remaining, Stage::Done], stages);
        assert_eq!(Stage::Done, Stage::Done.next());
    }

    #[test]
    fn check_recapture_square() {
        assert_eq!(NULL_SQUARE, MovePicker::recapture_square(None));
        assert_eq!(NULL_SQUARE, MovePicker::recapture_square(Some(NO_CAPTURE)));
        assert_eq!(28, MovePicker::recapture_square(Some((28 << 8) | 7)));
    }

    #[test]
    fn check_each_move_handed_out_once() {
        const POSITIONS: [&str; 6] = [
            START_POSITION,
            "r3k2r/p1ppqpb1/bn2pnp1/3PN3/1p2P3/2N2Q1p/PPPBBPPP/R3K2R w KQkq - 0 1",
            "8/2p5/3p4/KP5r/1R3p1k/8/4P1P1/8 w - - 0 1",
            "r3k2r/Pppp1ppp/1b3nbN/nP6/BBP1P3/q4N2/Pp1P2PP/R2Q1RK1 w kq - 0 1",
            "rnbq1k1r/pp1Pbppp/2p5/8/2B5/8/PPP1NnPP/RNBQK2R w KQ - 1 8",
            "rnbqkbnr/ppp1p1pp/8/3pPp2/8/8/PPPP1PPP/RNBQKBNR w KQkq f6 0 3",
        ];
        let mut move_picker = MovePicker::new();

        for fen in POSITIONS {
            let mut move_list = MoveList::from_fen(fen);
            move_list.generate_moves();
            let generated = move_list.get_moves().clone();

            // The hash moves contain a duplicate and a move absent from the move list,
            // and the killer moves overlap with the hash moves
            let hash_move = *generated.last().unwrap();
            let absent_move = Move::new(0, 63, 0, QUEEN);
            move_picker.store_killer(TEST_PLY, generated[0]);
            move_picker.store_killer(TEST_PLY, hash_move);

            move_picker.init_node(TEST_PLY, &generated, [Some(hash_move), Some(absent_move), Some(hash_move)],
                                  move_list.get_last_capture(), None);
            let picked = pick_all(&mut move_picker, &mut move_list, TEST_PLY);

            assert_each_move_once(&generated, &picked);
            assert_eq!(hash_move, picked[0]);

            // Initializing the node again starts over
            move_picker.init_node(TEST_PLY, &generated, [None; 3], move_list.get_last_capture(), None);
            let picked = pick_all(&mut move_picker, &mut move_list, TEST_PLY);

            assert_each_move_once(&generated, &picked);
        }
    }

    #[test]
    fn check_hash_moves_first() {
        let mut move_picker = MovePicker::new();
        let mut move_list = MoveList::from_fen(START_POSITION);
        move_list.generate_moves();
        let generated = move_list.get_moves().clone();

        let hash_moves = [Some(Move::new(1, 18, 0, KNIGHT)), Some(Move::new(11, 27, 0, PAWN)), Some(Move::new(8, 16, 0, PAWN))];
        move_picker.init_node(TEST_PLY, &generated, hash_moves, None, None);
        let picked = pick_all(&mut move_picker, &mut move_list, TEST_PLY);

        assert_each_move_once(&generated, &picked);
        assert_eq!(Move::new(1, 18, 0, KNIGHT), picked[0]);
        assert_eq!(Move::new(11, 27, 0, PAWN), picked[1]);
        assert_eq!(Move::new(8, 16, 0, PAWN), picked[2]);
    }

    #[test]
    fn check_hash_moves_absent_from_move_list() {
        let mut move_picker = MovePicker::new();
        let mut move_list = MoveList::from_fen(START_POSITION);
        move_list.generate_moves();
        let generated = move_list.get_moves().clone();

        // E.g. a move stored for a different position with a colliding zobrist hash
        let hash_moves = [Some(Move::new(0, 63, 0, QUEEN)), Some(Move::new(11, 27, 0, PAWN)), None];
        move_picker.init_node(TEST_PLY, &generated, hash_moves, None, None);
        let picked = pick_all(&mut move_picker, &mut move_list, TEST_PLY);

        assert_each_move_once(&generated, &picked);
        assert_eq!(Move::new(11, 27, 0, PAWN), picked[0]);
    }

    #[test]
    fn check_mvv_lva() {
        let mut move_picker = MovePicker::new();
        let mut move_list = MoveList::from_fen(MVV_LVA_POSITION);
        move_list.generate_moves();
        let generated = move_list.get_moves().clone();

        move_picker.init_node(TEST_PLY, &generated, [None; 3], move_list.get_last_capture(), None);
        let picked = pick_all(&mut move_picker, &mut move_list, TEST_PLY);

        assert_each_move_once(&generated, &picked);
        assert_eq!(Move::new(27, 34, 0, PAWN), picked[0]);
        assert_eq!(Move::new(17, 34, 0, KNIGHT), picked[1]);
        assert_eq!(Move::new(27, 36, 0, PAWN), picked[2]);
        assert_eq!(Move::new(29, 36, 0, BISHOP), picked[3]);
        assert_eq!(Move::new(4, 28, 0, QUEEN), picked[4]);
        assert!(picked[5..].iter().all(|piece_move| move_list.get_board().is_square_empty(piece_move.target)));
    }

    #[test]
    fn check_mvv_lva_with_recapture() {
        let mut move_picker = MovePicker::new();
        let mut move_list = MoveList::from_fen(RECAPTURE_POSITION);
        move_list.make_move(&Move::new(35, 28, 0, PAWN));
        move_list.generate_moves();
        let generated = move_list.get_moves().clone();

        move_picker.init_node(TEST_PLY, &generated, [None; 3], move_list.get_last_capture(), None);
        let picked = pick_all(&mut move_picker, &mut move_list, TEST_PLY);

        assert_each_move_once(&generated, &picked);
        assert_eq!(Move::new(4, 28, 0, QUEEN), picked[0]);
        assert_eq!(Move::new(27, 34, 0, PAWN), picked[1]);
        assert_eq!(Move::new(17, 34, 0, KNIGHT), picked[2]);
        assert_eq!(Move::new(27, 36, 0, PAWN), picked[3]);
        assert_eq!(Move::new(29, 36, 0, BISHOP), picked[4]);
    }

    #[test]
    fn check_stages_order_of_moves() {
        let mut move_picker = MovePicker::new();
        let mut move_list = MoveList::from_fen(MVV_LVA_POSITION);
        move_list.generate_moves();
        let generated = move_list.get_moves().clone();

        let hash_move = Move::new(6, 21, 0, KNIGHT);
        let quiet_killer = Move::new(8, 16, 0, PAWN);
        let capture_killer = Move::new(17, 34, 0, KNIGHT);
        move_picker.store_killer(TEST_PLY, quiet_killer);
        move_picker.store_killer(TEST_PLY, capture_killer);

        move_picker.init_node(TEST_PLY, &generated, [Some(hash_move), None, None], move_list.get_last_capture(), None);
        let picked = pick_all(&mut move_picker, &mut move_list, TEST_PLY);

        // Hash move, then 5 captures (the capture killer among them, in its MVV-LVA place),
        // then the quiet killer, then the remaining moves in the order of generation
        assert_each_move_once(&generated, &picked);
        assert_eq!(hash_move, picked[0]);
        assert_eq!(capture_killer, picked[2]);
        assert_eq!(quiet_killer, picked[6]);
        let remaining: Vec<Move> = generated.iter().copied().filter(|piece_move| !picked[..7].contains(piece_move)).collect();
        assert_eq!(remaining.as_slice(), &picked[7..]);
    }

    #[test]
    fn check_allowed_moves() {
        let mut move_picker = MovePicker::new();
        let mut move_list = MoveList::from_fen(START_POSITION);
        move_list.generate_moves();
        let generated = move_list.get_moves().clone();

        // Neither the hash move nor the killer move is allowed
        let allowed = [generated[3], generated[7]];
        move_picker.store_killer(0, generated[1]);
        move_picker.init_node(0, &generated, [Some(generated[0]), None, None], None, Some(&allowed));
        let picked = pick_all(&mut move_picker, &mut move_list, 0);

        assert_eq!(allowed.to_vec(), picked);
    }

    #[test]
    fn check_plies_are_independent() {
        let mut move_picker = MovePicker::new();
        let mut move_list = MoveList::from_fen(START_POSITION);
        move_list.generate_moves();
        let generated = move_list.get_moves().clone();

        move_picker.init_node(TEST_PLY, &generated, [None; 3], None, None);
        let first_move = move_picker.next_move(TEST_PLY, move_list.get_board()).unwrap();

        // A child node does not disturb the state of its parent
        move_picker.init_node(TEST_PLY + 1, &generated[..3], [None; 3], None, None);
        let child_picked = pick_all(&mut move_picker, &mut move_list, TEST_PLY + 1);
        assert_eq!(generated[..3].to_vec(), child_picked);

        let mut picked = vec![first_move];
        picked.extend(pick_all(&mut move_picker, &mut move_list, TEST_PLY));
        assert_each_move_once(&generated, &picked);
    }

    #[test]
    fn check_clear() {
        let mut move_picker = MovePicker::new();
        let mut move_list = MoveList::from_fen(START_POSITION);
        move_list.generate_moves();

        move_picker.store_killer(TEST_PLY, move_list.get_moves()[0]);
        move_picker.init_node(TEST_PLY, move_list.get_moves(), [None; 3], None, None);
        move_picker.next_move(TEST_PLY, move_list.get_board());

        move_picker.clear();
        assert_eq!(MovePicker::new(), move_picker);
    }

    #[test]
    fn test_store_killer_moves() {
        let mut move_picker = MovePicker::new();

        assert_eq!(None, move_picker.get_killer_moves(3)[0]);
        assert_eq!(None, move_picker.get_killer_moves(3)[1]);

        let first_move = Move::new(0, 1, 0, ROOK);
        let second_move = Move::new(8, 16, 0, PAWN);

        move_picker.store_killer(3, first_move);

        assert_eq!(Some(first_move), move_picker.get_killer_moves(3)[0]);
        assert_eq!(None, move_picker.get_killer_moves(3)[1]);

        move_picker.store_killer(3, second_move);

        assert_eq!(Some(second_move), move_picker.get_killer_moves(3)[0]);
        assert_eq!(Some(first_move), move_picker.get_killer_moves(3)[1]);

        move_picker.store_killer(2, first_move);

        assert_eq!(Some(second_move), move_picker.get_killer_moves(3)[0]);
        assert_eq!(Some(first_move), move_picker.get_killer_moves(3)[1]);
        assert_eq!(Some(first_move), move_picker.get_killer_moves(2)[0]);
        assert_eq!(None, move_picker.get_killer_moves(2)[1]);
    }

    // use std::time::Instant;
    // use crate::board::{Board, START_POSITION};
    // use crate::move_generator::{Move, MoveList};
    // use crate::piece::Piece::{BISHOP, KNIGHT, PAWN, QUEEN};
    // use crate::search::Engine;
    // use crate::transposition_table::NodeType::{BETA, EXACT};
    // use super::*;
    //
    // #[test]
    // fn test_construct_order_table() {
    //     let mut board = Board::new();
    //     board.read_fen(START_POSITION);
    //
    //     let move_list = MoveList::from_board(board);
    //     let engine = Engine::with_capacity(256);
    //
    //     let time = Instant::now();
    //     let order_table = engine.construct_order_table(&move_list);
    //     let duration = time.elapsed();
    //     println!("construct_order_table lasted for: {:?}", duration);
    //
    //     for piece_move in move_list.get_moves() {
    //         assert_eq!(0, *order_table.get(piece_move).unwrap());
    //     }
    //     assert_eq!(move_list.get_moves().len(), order_table.keys().len());
    // }
    //
    // #[test]
    // fn test_order_moves() {
    //     let mut board = Board::new();
    //     board.read_fen(START_POSITION);
    //
    //     let mut move_list = MoveList::from_board(board);
    //     move_list.generate_moves();
    //     let mut engine = Engine::with_capacity(256);
    //     engine.transposition_table.put_position(move_list.get_board(), 5, 200,
    //                                      &[Option::from(Move::new(1, 18, 0, KNIGHT)), Option::from(Move::new(12, 28, 0, PAWN)), None],
    //                                      EXACT);
    //
    //     let time = Instant::now();
    //     engine.order_moves(&mut move_list);
    //     let duration = time.elapsed();
    //     println!("order_moves lasted for: {:?}", duration);
    //     assert_eq!(Move::new(1, 18, 0, KNIGHT), move_list.get_moves()[0]);
    //     assert_eq!(Move::new(12, 28, 0, PAWN), move_list.get_moves()[1]);
    // }
    //
    // #[test]
    // fn check_apply_hash_move_pv_node_exact() {
    //     let mut board = Board::new();
    //     board.read_fen(START_POSITION);
    //
    //     let mut move_list = MoveList::from_board(board);
    //     move_list.generate_moves();
    //     let mut engine = Engine::with_capacity(256);
    //     engine.transposition_table.put_position(move_list.get_board(), 3, 200,
    //     &[Option::from(Move::new(1, 18, 0, KNIGHT)),
    //         Option::from(Move::new(11, 27, 0, PAWN)),
    //         Option::from(Move::new(8, 16, 0, PAWN))], EXACT);
    //     let mut order_table = engine.construct_order_table(&move_list);
    //
    //     let time = Instant::now();
    //     engine.apply_hash_move(&mut order_table, &move_list);
    //     let duration = time.elapsed();
    //     println!("apply_hash_move lasted for: {:?}", duration);
    //
    //     assert_eq!(HASH_MOVE_PRIORITY[0], *order_table.get(&Move::new(1, 18, 0, KNIGHT)).unwrap());
    //     assert_eq!(HASH_MOVE_PRIORITY[1], *order_table.get(&Move::new(11, 27, 0, PAWN)).unwrap());
    //     assert_eq!(HASH_MOVE_PRIORITY[2], *order_table.get(&Move::new(8, 16, 0, PAWN)).unwrap());
    // }
    //
    // #[test]
    // fn check_apply_hash_move_not_exact() {
    //     let mut board = Board::new();
    //     board.read_fen(START_POSITION);
    //
    //     let mut move_list = MoveList::from_board(board);
    //     move_list.generate_moves();
    //     let mut engine = Engine::with_capacity(256);
    //     engine.transposition_table.put_position(move_list.get_board(), 3, 200,
    //     &[Option::from(Move::new(1, 18, 0, KNIGHT)),
    //         Option::from(Move::new(11, 27, 0, PAWN)),
    //         None], BETA);
    //     let mut order_table = engine.construct_order_table(&move_list);
    //
    //     let time = Instant::now();
    //     engine.apply_hash_move(&mut order_table, &move_list);
    //     let duration = time.elapsed();
    //     println!("apply_hash_move lasted for: {:?}", duration);
    //
    //     assert_eq!(HASH_MOVE_PRIORITY[0], *order_table.get(&Move::new(1, 18, 0, KNIGHT)).unwrap());
    //     assert_eq!(HASH_MOVE_PRIORITY[1], *order_table.get(&Move::new(11, 27, 0, PAWN)).unwrap());
    // }
    //
    // #[test]
    // fn test_apply_mvv_lva() {
    //     let board = Board::from_fen(&"r1bqkbnr/ppp2ppp/8/3p1n2/2BpP3/6N1/PPP2PPP/RNBQK2R w KQkq - 0 1");
    //
    //     let mut move_list = MoveList::from_board(board);
    //     move_list.generate_moves();
    //     let mut engine = Engine::with_capacity(256);
    //     let mut order_table = engine.construct_order_table(&move_list);
    //
    //     let time = Instant::now();
    //     engine.apply_mvv_lva(&mut order_table, &move_list);
    //     let duration = time.elapsed();
    //     println!("apply_mvv_lva lasted for: {:?}", duration);
    //
    //     assert_eq!(CAPTURE_PRIORITY + VICTIM_PRIORITY[PAWN as usize] + AGGRESSOR_PRIORITY[BISHOP as usize],
    //                *order_table.get(&Move::new(29, 36, 0, BISHOP)).unwrap());
    //     assert_eq!(CAPTURE_PRIORITY + VICTIM_PRIORITY[PAWN as usize] + AGGRESSOR_PRIORITY[PAWN as usize],
    //                *order_table.get(&Move::new(27, 36, 0, PAWN)).unwrap());
    //     assert_eq!(CAPTURE_PRIORITY + VICTIM_PRIORITY[PAWN as usize] + AGGRESSOR_PRIORITY[QUEEN as usize],
    //                *order_table.get(&Move::new(4, 28, 0, QUEEN)).unwrap());
    //     assert_eq!(CAPTURE_PRIORITY + VICTIM_PRIORITY[KNIGHT as usize] + AGGRESSOR_PRIORITY[PAWN as usize],
    //                *order_table.get(&Move::new(27, 34, 0, PAWN)).unwrap());
    //     assert_eq!(CAPTURE_PRIORITY + VICTIM_PRIORITY[KNIGHT as usize] + AGGRESSOR_PRIORITY[KNIGHT as usize],
    //                *order_table.get(&Move::new(17, 34, 0, KNIGHT)).unwrap());
    // }
    //
    // #[test]
    // fn test_apply_mvv_lva_with_recapture() {
    //     let board = Board::from_fen(&"r1bqkbnr/ppp2ppp/8/3p1n2/2BpP3/6N1/PPP2PPP/RNBQK2R w KQkq - 0 1");
    //
    //     let mut move_list = MoveList::from_board(board);
    //     move_list.generate_moves();
    //     let mut engine = Engine::with_capacity(256);
    //     let mut order_table = engine.construct_order_table(&move_list);
    //
    //     let time = Instant::now();
    //     engine.apply_mvv_lva_with_recapture(&mut order_table, &move_list, 28);
    //     let duration = time.elapsed();
    //     println!("apply_mvv_lva lasted for: {:?}", duration);
    //
    //     assert_eq!(CAPTURE_PRIORITY + VICTIM_PRIORITY[PAWN as usize] + AGGRESSOR_PRIORITY[BISHOP as usize],
    //                *order_table.get(&Move::new(29, 36, 0, BISHOP)).unwrap());
    //     assert_eq!(CAPTURE_PRIORITY + VICTIM_PRIORITY[PAWN as usize] + AGGRESSOR_PRIORITY[PAWN as usize],
    //                *order_table.get(&Move::new(27, 36, 0, PAWN)).unwrap());
    //     assert_eq!(CAPTURE_PRIORITY + VICTIM_PRIORITY[PAWN as usize] + AGGRESSOR_PRIORITY[QUEEN as usize] + RECAPTURE_PRIORITY,
    //                *order_table.get(&Move::new(4, 28, 0, QUEEN)).unwrap());
    //     assert_eq!(CAPTURE_PRIORITY + VICTIM_PRIORITY[KNIGHT as usize] + AGGRESSOR_PRIORITY[PAWN as usize],
    //                *order_table.get(&Move::new(27, 34, 0, PAWN)).unwrap());
    //     assert_eq!(CAPTURE_PRIORITY + VICTIM_PRIORITY[KNIGHT as usize] + AGGRESSOR_PRIORITY[KNIGHT as usize],
    //                *order_table.get(&Move::new(17, 34, 0, KNIGHT)).unwrap());
    // }
    //
    // #[test]
    // fn test_apply_killer_moves() {
    //     let mut board = Board::new();
    //     board.read_fen(START_POSITION);
    //
    //     let mut move_list = MoveList::from_board(board);
    //     move_list.generate_moves();
    //     let mut engine = Engine::with_capacity(256);
    //     engine.transposition_table.put_position(move_list.get_board(), 3, 200,
    //     &[Option::from(Move::new(1, 18, 0, KNIGHT)),
    //         Option::from(Move::new(11, 27, 0, PAWN)),
    //         None], BETA);
    //     let mut order_table = engine.construct_order_table(&move_list);
    //
    //     let time = Instant::now();
    //     engine.apply_hash_move(&mut order_table, &move_list);
    //     let duration = time.elapsed();
    //     println!("apply_hash_move lasted for: {:?}", duration);
    //
    //     assert_eq!(HASH_MOVE_PRIORITY[0], *order_table.get(&Move::new(1, 18, 0, KNIGHT)).unwrap());
    //     assert_eq!(HASH_MOVE_PRIORITY[1], *order_table.get(&Move::new(11, 27, 0, PAWN)).unwrap());
    //
    //     for i in 8..16 {
    //         assert_eq!(0, *order_table.get(&Move::new(i, i+8, 0, PAWN)).unwrap());
    //     }
    // }
}