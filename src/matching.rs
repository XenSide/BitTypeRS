use crate::vault::{Entry,association};
use strsim::damerau_levenshtein;

fn tokens(text:&str)->impl Iterator<Item=&str> {
    text.split(|c:char|!c.is_alphanumeric()).filter(|t|!t.is_empty())
}

/// Whole words only: "EA" must not match the "ea" inside "Steam".
fn phrase(text:&str,part:&str)->bool{
    let part:Vec<_>=tokens(part).collect();
    let text:Vec<_>=tokens(text).collect();
    !part.is_empty() && text.windows(part.len()).any(|w|w==part.as_slice())
}

fn near(a:&str,b:&str)->bool{
    let n=a.chars().count();
    let m=b.chars().count();
    if !(5..=48).contains(&n) || !(5..=48).contains(&m) {return false}
    let tolerance=if n.min(m)>=9 {2}else{1};
    n.abs_diff(m)<=tolerance && damerau_levenshtein(a,b)<=tolerance
}

fn distinctive(s:&str)->bool{
    s.len()>=3 && !matches!(s,"app"|"www"|"com"|"net"|"org"|"co"|"io"|"dev"|"login"|"sign"|"personal"|"work"|"account"|"accounts"|"home"|"page"|"https"|"http"|"browser"|"online"|"password"|"secure"|"auth"|"mozilla"|"firefox"|"google"|"chrome"|"microsoft"|"edge"|"brave"|"client"|"desktop"|"windows"|"mail")
}

pub struct Window {
    title:String,
    exe:String,
    words:Vec<String>,
}
impl Window{
    pub fn new(title:&str,exe:&str)->Self{
        let title=title.to_lowercase();
        let exe=exe.to_lowercase();
        let stem=exe.strip_suffix(".exe").unwrap_or(&exe);
        let mut words:Vec<_>=tokens(&title).filter(|s|distinctive(s)).map(str::to_owned).collect();
        if distinctive(stem){words.push(stem.into());}
        Self{title,exe,words}
    }
    fn score(&self,e:&Entry)->u8{
        if e.rules.iter().any(|r|association(r,&self.title)) || e.uris.iter().any(|u|{
            u.strip_prefix("apptitle://").is_some_and(|t|phrase(&self.title,&t.to_lowercase())) ||
            u.strip_prefix("desktopapp://").is_some_and(|s|!s.is_empty() && s.eq_ignore_ascii_case(&self.exe))
        }){return 100}
        let name=e.name.to_lowercase();
        let stem=self.exe.strip_suffix(".exe").unwrap_or(&self.exe);
        // The whole title or program named exactly like the login beats the name appearing in it.
        if !name.is_empty() && (name==self.title.trim() || name==self.exe || name==stem){return 97}
        if phrase(&self.title,&name){return 95}
        // Whole words only, no typo tolerance: "Origin" must not match "Original profile".
        // Fuzzy matching is for what the user types into the search field.
        for term in tokens(&name).chain(e.host.as_deref().into_iter().flat_map(tokens)).filter(|s|distinctive(s)){
            if self.words.iter().any(|word|word==term){return 90}
        }
        for uri in &e.uris{
            if uri.starts_with("apptitle://") || uri.starts_with("desktopapp://"){continue}
            let host=url::Url::parse(uri).ok().and_then(|u|u.host_str().map(str::to_lowercase));
            if host.is_some_and(|h|phrase(&self.title,h.strip_prefix("www.").unwrap_or(&h))){return 95}
        }
        0
    }
    pub fn ranked(&self,entries:&[Entry])->Vec<usize>{
        let mut scores:Vec<_>=entries.iter().enumerate().filter_map(|(i,e)|{
            let s=self.score(e);
            (s>0).then_some((s,i))
        }).collect();
        scores.sort_by_key(|&(s,_)|std::cmp::Reverse(s));
        scores.into_iter().map(|(_,i)|i).collect()
    }
}
pub fn search(e:&Entry,query:&str)->bool{
    query.split_whitespace().all(|q| {
        let q=q.to_lowercase();
        [&e.name,&e.user,&e.folder,&e.url].iter().any(|s|{
            let lower=s.to_lowercase();
            lower.contains(&q)||tokens(&lower).any(|w|near(&q,w))
        })
    })
}

#[cfg(test)]
mod tests{
    use super::*;
    #[test] fn browser_and_program_names(){
        let mut entry=crate::vault::demo_entries().unwrap().remove(0);
        entry.name="Amazon Work".into();
        entry.host=Some("amazon.it".into());
        entry.uris.clear();
        assert_eq!(Window::new("Amazon.it - Your orders - Mozilla Firefox","firefox.exe").score(&entry),90);
        assert_eq!(Window::new("Amazno login","chrome.exe").score(&entry),0);
        let mut origin=entry.clone();
        origin.name="Origin".into();
        origin.host=None;
        assert_eq!(Window::new("Talk - YouTube — Original profile — Mozilla Firefox","firefox.exe").score(&origin),0);
        assert!(Window::new("Sign in","Amazon.exe").score(&entry)>0);
        assert_eq!(Window::new("Other account - Mozilla Firefox","firefox.exe").score(&entry),0);
        assert!(search(&entry,"amzaon"));
    }
    #[test] fn whole_words_rank_first(){
        let mut entries=crate::vault::demo_entries().unwrap();
        entries.truncate(2);
        for (e,name) in entries.iter_mut().zip(["EA","Steam"]){
            e.name=name.into();
            e.host=None;
            e.uris=vec![format!("apptitle://{name}")];
        }
        let window=Window::new("Steam","steamwebhelper.exe");
        assert_eq!(window.ranked(&entries),vec![1]);
        entries[0].uris.clear();
        entries[1].uris.clear();
        assert_eq!(window.ranked(&entries),vec![1]);
        assert!(phrase("battle.net login","battle.net") && !phrase("steam","ea"));
    }
}
