import re,sys,shutil
shutil.copy('C:/Users/rsean/filescape-t0002-tools/probes/win_probes_xvol.rs','src/win_probes_xvol.rs')
p='src/transfer.rs'
s=open(p,encoding='utf-8',newline='').read()
nl='\r\n' if '\r\n' in s else '\n'
n=0
for anchor in ['after_copy::run(from, to);','pub(crate) mod after_copy {']:
    i=s.index(anchor)
    j=s.rfind('#[cfg(',0,i)
    k=s.index(']',j)
    line=s[j:k+1]
    new='#[cfg(all(test, any(target_os = "macos", target_os = "linux", windows)))]'
    s=s[:j]+new+s[k+1:]; n+=1
    print('widened:',line,'->',new)
s=s.rstrip('\r\n')+nl+nl+('#[cfg(all(test, windows))]\n#[path = "win_probes_xvol.rs"]\nmod win_probes_xvol;').replace('\n',nl)+nl
open(p,'w',encoding='utf-8',newline='').write(s)
