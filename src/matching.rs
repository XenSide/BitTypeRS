use crate::vault::{Entry,association,has};
use strsim::damerau_levenshtein;

fn tokens(text:&str)->impl Iterator<Item=&str> {
    text.split(|c:char|!c.is_alphanumeric()).filter(|t|!t.is_empty())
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
            u.strip_prefix("apptitle://").is_some_and(|t|has(&self.title,t)) ||
            u.strip_prefix("desktopapp://").is_some_and(|s|!s.is_empty() && s.eq_ignore_ascii_case(&self.exe))
        }){return 100}
        let name=e.name.to_lowercase();
        let stem=self.exe.strip_suffix(".exe").unwrap_or(&self.exe);
        if !name.is_empty() && (name==self.exe || name==stem || self.title.contains(&name)){return 95}
        let mut score=0;
        for term in tokens(&name).chain(e.host.as_deref().into_iter().flat_map(tokens)).filter(|s|distinctive(s)){
            for word in &self.words{
                if term==word {return 90}
                if term.len()>=5 && word.contains(term){score=score.max(78)}
                else if score<65 && near(term,word){score=65}
            }
        }
        for uri in &e.uris{
            if uri.starts_with("apptitle://") || uri.starts_with("desktopapp://"){continue}
            if has(&self.title,uri) || url::Url::parse(uri).ok().and_then(|u|u.host_str().map(|h|has(&self.title,h))).unwrap_or(false){return 95}
        }
        score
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
        assert!(Window::new("Amazno login","chrome.exe").score(&entry)>0);
        assert!(Window::new("Sign in","Amazon.exe").score(&entry)>0);
        assert_eq!(Window::new("Other account - Mozilla Firefox","firefox.exe").score(&entry),0);
        assert!(search(&entry,"amzaon"));
    }
}
