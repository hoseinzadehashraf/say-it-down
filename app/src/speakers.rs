//! Tells from voice prints who said what. Nobody says how many people there are.

use crate::people::Known;
use crate::voiceprint::{Print, likeness, normalise};

/// Something that one person said.
#[derive(Clone, Debug)]
pub struct Piece {
    /// None if it was too short, or there is no model for it.
    pub print: Option<Print>,
    /// How long it is. A print of more sound says more.
    pub seconds: f32,
    /// When it began.
    pub start: f32,
}

/// Prints are of the same person if they are at least so much alike. From 0.40 to 0.43 was best in 19 recordings of
/// meetings, talks and broadcasts: some of AMI and VoxConverse, and four others.
const SAME: f32 = 0.42;
/// The print of a shorter piece is only good to choose among the people who are known.
const SOLID: f32 = 1.2;
/// Such a choice needs this.
const CLOSE: f32 = 0.1;
/// Who hardly spoke is one of the others with this.
const RATHER: f32 = 0.3;
/// Who says no more than this in all is rather one of the others, badly heard, if they are close.
const PASSING: f32 = 3.0;
/// A piece whose voice says nothing belongs to who spoke this shortly before or after.
const NEAR: f32 = 1.0;
/// Someone from an earlier meeting is at least so much alike. In 33 meetings of AMI, with 35 people, the same person was
/// 0.7 or more, and others were 0.6 or less.
const KNOWN: f32 = 0.65;
/// It takes this much speech to recognise someone. With 4 seconds or less, a few got the name of another.
const ENOUGH: f32 = 5.0;
/// And this much to remember them.
pub const MEMORABLE: f32 = 3.0;

/// The voice of one person, from all that they said.
#[derive(Clone, Debug)]
pub struct Voice {
    pub print: Print,
    /// In about seconds of speech, without the short pieces.
    pub weight: f32,
}

/// The prints of one person.
#[derive(Clone)]
struct Group {
    sum: Print,
    weight: f32,
    /// Without the short pieces.
    solid: f32,
}

impl Group {
    fn new(print: &Print, seconds: f32) -> Group {
        // Above a few seconds, more sound no longer makes a print much better
        let weight = seconds.clamp(0.1, 4.0);
        Group { sum: print.iter().map(|x| x * weight).collect(), weight, solid: if seconds >= SOLID { weight } else { 0.0 } }
    }

    fn add(&mut self, other: &Group) {
        self.sum.iter_mut().zip(&other.sum).for_each(|(a, b)| *a += b);
        self.weight += other.weight;
        self.solid += other.solid;
    }

    /// The average over all pairs of their prints.
    fn likeness(&self, other: &Group) -> f32 {
        likeness(&self.sum, &other.sum) / (self.weight * other.weight)
    }
}

impl Group {
    fn voice(&self) -> Voice {
        let mut print = self.sum.clone();
        normalise(&mut print);
        Voice { print, weight: self.solid }
    }
}

fn closest(group: &Group, among: &[Group]) -> Option<(usize, f32)> {
    among.iter().map(|g| g.likeness(group)).enumerate().max_by(|a, b| a.1.total_cmp(&b.1))
}

/// Numbers people while they speak, knowing only what was said until then.
#[derive(Default)]
pub struct Live {
    groups: Vec<Group>,
    /// Who spoke last, and until when.
    last: Option<(usize, f32)>,
}

impl Live {
    /// The number of the person, from 0, or None if it can't be told.
    pub fn who(&mut self, piece: &Piece) -> Option<usize> {
        let heard = piece.print.as_ref().and_then(|print| {
            let group = Group::new(print, piece.seconds);
            match closest(&group, &self.groups) {
                Some((i, alike)) if alike >= if piece.seconds < SOLID { CLOSE } else { SAME } => {
                    self.groups[i].add(&group);
                    Some(i)
                }
                _ if piece.seconds >= SOLID => {
                    self.groups.push(group);
                    Some(self.groups.len() - 1)
                }
                _ => None,
            }
        });
        let who = heard.or(self.last.filter(|last| piece.start - last.1 < NEAR).map(|last| last.0));
        if let Some(who) = who {
            self.last = Some((who, piece.start + piece.seconds));
        }
        who
    }

    /// Of everyone so far, by their number.
    pub fn voices(&self) -> Vec<Option<Voice>> {
        self.groups.iter().map(|group| Some(group.voice())).collect()
    }
}

/// The voices of the people that `who_said_what` found, by their number. None if they said nothing that is long enough.
pub fn voices(pieces: &[Piece], who: &[Option<usize>]) -> Vec<Option<Voice>> {
    let mut groups: Vec<Option<Group>> = vec![None; who.iter().flatten().max().map_or(0, |most| most + 1)];
    for (piece, who) in pieces.iter().zip(who) {
        if let (Some(print), Some(who), true) = (&piece.print, who, piece.seconds >= SOLID) {
            let new = Group::new(print, piece.seconds);
            match &mut groups[*who] {
                Some(group) => group.add(&new),
                none => *none = Some(new),
            }
        }
    }
    groups.iter().map(|group| group.as_ref().map(Group::voice)).collect()
}

/// Who of the known people each voice is, if any. Nobody is two of them. `taken`: who is already found.
pub fn recognise(voices: &[Option<Voice>], known: &[Known], taken: &[String]) -> Vec<Option<String>> {
    let mut pairs = vec![];
    for (i, voice) in voices.iter().enumerate() {
        for (voice, known) in voice.iter().flat_map(|voice| known.iter().map(move |k| (voice, k))) {
            let alike = likeness(&voice.print, &known.print);
            if voice.weight >= ENOUGH && alike >= KNOWN && !taken.contains(&known.name) {
                pairs.push((alike, i, &known.name));
            }
        }
    }
    pairs.sort_by(|a, b| b.0.total_cmp(&a.0));
    let mut found = vec![None; voices.len()];
    for (_, i, name) in pairs {
        if found[i].is_none() && !found.contains(&Some(name)) {
            found[i] = Some(name);
        }
    }
    found.into_iter().map(|name| name.cloned()).collect()
}

/// Numbers people when all is said, in the order in which they first spoke. Better than `Live`, which can't take back
/// what it thought at the beginning. `pieces` are in the order of time.
pub fn who_said_what(pieces: &[Piece]) -> Vec<Option<usize>> {
    let print_of = |i: usize| pieces[i].print.as_ref().map(|print| Group::new(print, pieces[i].seconds));
    let solid: Vec<usize> = (0..pieces.len()).filter(|&i| pieces[i].seconds >= SOLID && pieces[i].print.is_some()).collect();
    let (mut groups, members) = join(solid.iter().filter_map(|&i| print_of(i)).collect());
    let mut who = vec![None; pieces.len()];
    for (group, members) in members.iter().enumerate() {
        members.iter().for_each(|&m| who[solid[m]] = Some(group));
    }

    // People who hardly spoke
    let mut seconds = vec![0.0; groups.len()];
    solid.iter().for_each(|&i| seconds[who[i].unwrap()] += pieces[i].seconds);
    for i in 0..groups.len() {
        let others: Vec<usize> = (0..groups.len()).filter(|&j| j != i && seconds[j] > PASSING).collect();
        let among: Vec<Group> = others.iter().map(|&j| groups[j].clone()).collect();
        if seconds[i] <= PASSING
            && let Some((j, alike)) = closest(&groups[i], &among)
            && alike >= RATHER
        {
            who.iter_mut().filter(|w| **w == Some(i)).for_each(|w| *w = Some(others[j]));
            let gone = groups[i].clone();
            groups[others[j]].add(&gone);
        }
    }

    // Short pieces: by their voice, or else by who spoke just before or after
    let taken: Vec<usize> = (0..groups.len()).filter(|g| who.contains(&Some(*g))).collect();
    let among: Vec<Group> = taken.iter().map(|&g| groups[g].clone()).collect();
    for i in 0..pieces.len() {
        if who[i].is_none()
            && let Some((j, _)) = print_of(i).and_then(|print| closest(&print, &among)).filter(|c| c.1 >= CLOSE)
        {
            who[i] = Some(taken[j]);
        }
    }
    let known = who.clone();
    let end = |i: usize| pieces[i].start + pieces[i].seconds;
    for i in (0..pieces.len()).filter(|&i| known[i].is_none()) {
        let before = (0..i).next_back().map(|j| (pieces[i].start - end(j), known[j]));
        let after = pieces.get(i + 1).map(|next| (next.start - end(i), known[i + 1]));
        let nearest = [before, after].into_iter().flatten().filter(|n| n.0 < NEAR && n.1.is_some()).min_by(|a, b| a.0.total_cmp(&b.0));
        who[i] = nearest.and_then(|n| n.1);
    }

    let mut order = vec![];
    for group in who.iter().flatten() {
        if !order.contains(group) {
            order.push(*group);
        }
    }
    who.into_iter().map(|w| w.map(|group| order.iter().position(|o| *o == group).unwrap())).collect()
}

/// Joins what is of the same person. Returns the groups, and which of the first ones are in each.
fn join(mut groups: Vec<Group>) -> (Vec<Group>, Vec<Vec<usize>>) {
    /// Joining takes much longer the more there are, and a long meeting has thousands. So this many at a time are joined
    /// first, about ten minutes of talk, and then the people in them.
    const BLOCK: usize = 150;
    let mut members: Vec<Vec<usize>> = (0..groups.len()).map(|i| vec![i]).collect();
    let block = |groups: &[Group], members: &[Vec<usize>]| {
        let (joined, of) = join_block(groups.to_vec());
        (joined, of.iter().map(|of| of.iter().flat_map(|&i| members[i].iter().copied()).collect()).collect::<Vec<Vec<usize>>>())
    };
    while groups.len() > BLOCK {
        let blocks: Vec<_> = groups.chunks(BLOCK).zip(members.chunks(BLOCK)).map(|(g, m)| block(g, m)).collect();
        let before = groups.len();
        (groups, members) = (blocks.iter().flat_map(|b| b.0.clone()).collect(), blocks.into_iter().flat_map(|b| b.1).collect());
        if groups.len() * 2 > before {
            break; // no use going on like this
        }
    }
    block(&groups, &members)
}

/// Joins the two groups that are most alike, again and again, while they are the same person.
fn join_block(mut groups: Vec<Group>) -> (Vec<Group>, Vec<Vec<usize>>) {
    let count = groups.len();
    let mut members: Vec<Vec<usize>> = (0..count).map(|i| vec![i]).collect();
    let mut gone = vec![false; count];
    // Of each group, the closest one after it
    let find = |i: usize, groups: &[Group], gone: &[bool]| {
        (i + 1..count).filter(|&j| !gone[j]).map(|j| (j, groups[i].likeness(&groups[j]))).max_by(|a, b| a.1.total_cmp(&b.1)).unwrap_or((i, f32::MIN))
    };
    let mut best: Vec<(usize, f32)> = (0..count).map(|i| find(i, &groups, &gone)).collect();
    while let Some(i) = (0..count).filter(|&i| !gone[i]).max_by(|&a, &b| best[a].1.total_cmp(&best[b].1)).filter(|&i| best[i].1 >= SAME) {
        let j = best[i].0;
        let other = groups[j].clone();
        groups[i].add(&other);
        gone[j] = true;
        let moved = std::mem::take(&mut members[j]);
        members[i].extend(moved);
        for k in (0..count).filter(|&k| !gone[k]) {
            if k == i || best[k].0 == i || best[k].0 == j {
                best[k] = find(k, &groups, &gone);
            } else if k < i {
                let alike = groups[k].likeness(&groups[i]);
                if alike > best[k].1 {
                    best[k] = (i, alike);
                }
            }
        }
    }
    let left: Vec<usize> = (0..count).filter(|&i| !gone[i]).collect();
    (left.iter().map(|&i| groups[i].clone()).collect(), left.iter().map(|&i| std::mem::take(&mut members[i])).collect())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::voiceprint::normalise;

    /// People are directions, and every piece is a little off.
    fn piece(person: usize, start: f32, seconds: f32) -> Piece {
        let mut print: Print = (0..64).map(|i| ((i * 37 + (start * 10.0) as usize * 101) % 17) as f32 / 17.0 - 0.5).map(|x| x * 0.4).collect();
        print[person] += 1.6;
        normalise(&mut print);
        Piece { print: Some(print), seconds, start }
    }

    fn unclear(start: f32) -> Piece {
        Piece { print: None, seconds: 0.4, start }
    }

    #[test]
    fn tells_people_apart_and_numbers_them_as_they_come() {
        let pieces: Vec<Piece> = [7, 3, 7, 5, 3, 3, 5].iter().enumerate().map(|(i, &p)| piece(p, i as f32 * 4.0, 3.0)).collect();
        let expected = [0, 1, 0, 2, 1, 1, 2].map(Some);
        assert_eq!(who_said_what(&pieces), expected);
        let mut live = Live::default();
        assert_eq!(pieces.iter().map(|p| live.who(p)).collect::<Vec<_>>(), expected);
    }

    #[test]
    fn a_short_answer_never_makes_a_new_person() {
        let pieces = [piece(1, 0.0, 3.0), piece(2, 5.0, 3.0), piece(1, 9.0, 0.7), piece(9, 20.0, 0.7)];
        assert_eq!(who_said_what(&pieces), [Some(0), Some(1), Some(0), None]);
        let mut live = Live::default();
        assert_eq!(pieces.each_ref().map(|p| live.who(p)), [Some(0), Some(1), Some(0), None]);
    }

    #[test]
    fn words_without_a_voice_belong_to_who_speaks_around_them() {
        let pieces = [piece(1, 0.0, 3.0), unclear(3.2), piece(2, 10.0, 3.0), unclear(30.0)];
        assert_eq!(who_said_what(&pieces), [Some(0), Some(0), Some(1), None]);
        assert_eq!(who_said_what(&[unclear(0.0)]), [None]);
        assert_eq!(who_said_what(&[]), []);
    }

    #[test]
    fn recognises_people_from_earlier_meetings() {
        let known = |name: &str, person: usize| Known { name: name.into(), is_here: false, print: piece(person, 0.3, 3.0).print.unwrap() };
        let voice = |person: usize, weight: f32| Some(Voice { print: piece(person, 1.7, 3.0).print.unwrap(), weight });
        let all = [known("Sara", 3), known("Tom", 5), known("Sara", 8)];
        let some = |name: &str| Some(name.to_string());
        assert_eq!(recognise(&[voice(5, 30.0), voice(1, 30.0), voice(3, 30.0), None], &all, &[]), [some("Tom"), None, some("Sara"), None]);
        assert_eq!(recognise(&[voice(8, 30.0)], &all, &[]), [some("Sara")], "sounds different in another meeting");
        assert_eq!(recognise(&[voice(5, 1.0)], &all, &[]), [None], "too little to be sure");
        assert_eq!(recognise(&[voice(3, 30.0), voice(3, 30.0)], &all, &[]).iter().flatten().count(), 1, "nobody is two people");
        assert_eq!(recognise(&[voice(3, 30.0)], &all, &["Sara".into()]), [None]);
    }

    #[test]
    fn a_long_meeting_is_quick() {
        let pieces: Vec<Piece> = (0..3000).map(|i| piece(i * i % 5, i as f32 * 2.0, 1.8)).collect();
        let begin = std::time::Instant::now();
        let who = who_said_what(&pieces);
        assert!(begin.elapsed().as_secs() < 10, "{:?}", begin.elapsed());
        assert_eq!(who.iter().flatten().max(), Some(&2), "i * i leaves only 0, 1 and 4");
    }
}
