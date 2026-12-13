// Gameplay tags: `tags register|add|remove|addleaf|check|match|valid|list`, evaluated with the
// stock FGameplayTag, FGameplayTagContainer and FGameplayTagQuery and reported as events.
// The tags a scene uses must be listed in Config/DefaultGameplayTags.ini.

#include "ConformanceFramework.h"

#include "GameplayTagContainer.h"
#include "GameplayTagsManager.h"

DEFINE_LOG_CATEGORY_STATIC(LogUnrealRsTags, Log, All);

namespace
{
	TMap<FString, FGameplayTagContainer> GContainers;

	bool Tag(const FString& Name, FGameplayTag& Out)
	{
		Out = FGameplayTag::RequestGameplayTag(FName(*Name), false);
		if (!Out.IsValid())
		{
			UE_LOG(LogUnrealRsTags, Error, TEXT("'%s' is not a gameplay tag (list it in DefaultGameplayTags.ini)"), *Name);
			return false;
		}
		return true;
	}

	bool TagList(const FString& Text, FGameplayTagContainer& Out)
	{
		TArray<FString> Names;
		Text.ParseIntoArray(Names, TEXT(","), true);
		for (const FString& Name : Names)
		{
			FGameplayTag T;
			if (Name == TEXT("-"))
			{
				continue;
			}
			if (!Tag(Name, T))
			{
				return false;
			}
			Out.AddTag(T);
		}
		return true;
	}

	FString Sorted(const FGameplayTagContainer& Tags)
	{
		TArray<FString> Names;
		for (const FGameplayTag& T : Tags)
		{
			Names.Add(T.ToString());
		}
		Names.Sort();
		return Names.Num() ? FString::Join(Names, TEXT(",")) : TEXT("-");
	}

	/** any(A,B) all() none(A) anyexact() allexact() anyexpr(e,e) allexpr() noexpr() */
	bool ParseExpr(const FString& Text, int32& Pos, FGameplayTagQueryExpression& Out)
	{
		const int32 Open = Text.Find(TEXT("("), ESearchCase::CaseSensitive, ESearchDir::FromStart, Pos);
		if (Open == INDEX_NONE)
		{
			return false;
		}
		const FString Kind = Text.Mid(Pos, Open - Pos);
		Pos = Open + 1;
		const bool bExprs = Kind.EndsWith(TEXT("expr"));
		if (Kind == TEXT("any")) { Out.AnyTagsMatch(); }
		else if (Kind == TEXT("all")) { Out.AllTagsMatch(); }
		else if (Kind == TEXT("none")) { Out.NoTagsMatch(); }
		else if (Kind == TEXT("anyexact")) { Out.AnyTagsExactMatch(); }
		else if (Kind == TEXT("allexact")) { Out.AllTagsExactMatch(); }
		else if (Kind == TEXT("anyexpr")) { Out.AnyExprMatch(); }
		else if (Kind == TEXT("allexpr")) { Out.AllExprMatch(); }
		else if (Kind == TEXT("noexpr")) { Out.NoExprMatch(); }
		else { return false; }
		while (Pos < Text.Len() && Text[Pos] != TEXT(')'))
		{
			if (bExprs)
			{
				FGameplayTagQueryExpression Sub;
				if (!ParseExpr(Text, Pos, Sub))
				{
					return false;
				}
				Out.AddExpr(Sub);
			}
			else
			{
				int32 End = Pos;
				while (End < Text.Len() && Text[End] != TEXT(',') && Text[End] != TEXT(')'))
				{
					++End;
				}
				FGameplayTag T;
				if (!Tag(Text.Mid(Pos, End - Pos), T))
				{
					return false;
				}
				Out.AddTag(T);
				Pos = End;
			}
			if (Pos < Text.Len() && Text[Pos] == TEXT(','))
			{
				++Pos;
			}
		}
		if (Pos >= Text.Len())
		{
			return false;
		}
		++Pos;
		return true;
	}
}

bool UnrealRsTagsCommand(const TArray<FString>& Tokens)
{
	if (Tokens.Num() < 2)
	{
		return false;
	}
	const FString& Sub = Tokens[1];
	auto Event = [](const FString& Text) { UnrealRsFramework::AddEvent(Text); };
	if (Sub == TEXT("register"))
	{
		// Registered in DefaultGameplayTags.ini: check that each one is there.
		for (int32 i = 2; i < Tokens.Num(); ++i)
		{
			FGameplayTag T;
			if (!Tag(Tokens[i], T))
			{
				return false;
			}
		}
		return true;
	}
	if (Sub == TEXT("valid") && Tokens.Num() == 3)
	{
		const FGameplayTag T = FGameplayTag::RequestGameplayTag(FName(*Tokens[2]), false);
		Event(FString::Printf(TEXT("TagValid %s %s"), *Tokens[2], T.IsValid() ? TEXT("true") : TEXT("false")));
		return true;
	}
	if (Sub == TEXT("match") && Tokens.Num() == 4)
	{
		FGameplayTag A, B;
		if (!Tag(Tokens[2], A) || !Tag(Tokens[3], B))
		{
			return false;
		}
		Event(FString::Printf(TEXT("TagMatch %s %s %s %s %d"), *Tokens[2], *Tokens[3],
			A.MatchesTag(B) ? TEXT("true") : TEXT("false"), A.MatchesTagExact(B) ? TEXT("true") : TEXT("false"),
			A.MatchesTagDepth(B)));
		return true;
	}
	if (Tokens.Num() < 3)
	{
		return false;
	}
	FGameplayTagContainer& Tags = GContainers.FindOrAdd(Tokens[2]);
	if (Sub == TEXT("add") || Sub == TEXT("remove") || Sub == TEXT("addleaf"))
	{
		for (int32 i = 3; i < Tokens.Num(); ++i)
		{
			FGameplayTag T;
			if (!Tag(Tokens[i], T))
			{
				return false;
			}
			if (Sub == TEXT("add")) { Tags.AddTag(T); }
			else if (Sub == TEXT("addleaf")) { Tags.AddLeafTag(T); }
			else { Tags.RemoveTag(T); }
		}
		return true;
	}
	if (Sub == TEXT("list"))
	{
		const bool bParents = Tokens.Num() == 4 && Tokens[3] == TEXT("parents=true");
		Event(FString::Printf(TEXT("TagList %s %s%s"), *Tokens[2], *Sorted(bParents ? Tags.GetGameplayTagParents() : Tags),
			bParents ? TEXT(" parents") : TEXT("")));
		return true;
	}
	if (Sub == TEXT("check") && Tokens.Num() == 5)
	{
		const FString& Fn = Tokens[3];
		const FString& Arg = Tokens[4];
		bool bResult;
		if (Fn == TEXT("query"))
		{
			FGameplayTagQueryExpression Expr;
			int32 Pos = 0;
			FGameplayTagQuery Query;
			if (Arg == TEXT("empty"))
			{
				bResult = Tags.MatchesQuery(Query);
			}
			else
			{
				if (!ParseExpr(Arg, Pos, Expr) || Pos != Arg.Len())
				{
					UE_LOG(LogUnrealRsTags, Error, TEXT("bad query '%s'"), *Arg);
					return false;
				}
				Query = FGameplayTagQuery::BuildQuery(Expr);
				bResult = Tags.MatchesQuery(Query);
			}
		}
		else if (Fn == TEXT("has") || Fn == TEXT("hasexact"))
		{
			FGameplayTag T;
			if (!Tag(Arg, T))
			{
				return false;
			}
			bResult = Fn == TEXT("has") ? Tags.HasTag(T) : Tags.HasTagExact(T);
		}
		else
		{
			FGameplayTagContainer Other;
			if (!TagList(Arg, Other))
			{
				return false;
			}
			if (Fn == TEXT("hasany")) { bResult = Tags.HasAny(Other); }
			else if (Fn == TEXT("hasanyexact")) { bResult = Tags.HasAnyExact(Other); }
			else if (Fn == TEXT("hasall")) { bResult = Tags.HasAll(Other); }
			else if (Fn == TEXT("hasallexact")) { bResult = Tags.HasAllExact(Other); }
			else { return false; }
		}
		Event(FString::Printf(TEXT("TagCheck %s %s %s %s"), *Tokens[2], *Fn, *Arg, bResult ? TEXT("true") : TEXT("false")));
		return true;
	}
	return false;
}
