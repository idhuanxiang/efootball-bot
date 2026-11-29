import re, sys
class F:
    def __init__(self, p):
        self.p=p
        raw=open(p,'rb').read().decode('utf-8')
        self.crlf='\r\n' in raw
        self.s=raw.replace('\r\n','\n')
    def rep(self,a,b):
        assert a in self.s, (self.p, a[:70])
        self.s=self.s.replace(a,b,1)
    def sub(self,pat,repl):
        s2,n=re.subn(pat, lambda m: repl, self.s, count=1, flags=re.S)
        assert n==1, (self.p, pat[:60])
        self.s=s2
    def save(self):
        out=self.s.replace('\n','\r\n') if self.crlf else self.s
        open(self.p,'wb').write(out.encode('utf-8'))
        print('saved', self.p)
